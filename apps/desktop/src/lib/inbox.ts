// Bandeja «Te necesita» (#83) y avisos de escritorio (#93): la lógica sin interfaz.

import { MORE } from './browser-handoff.ts';
import type { Approval, ApprovalExplain, AttentionItem, Dispatch, Question } from './types';

/** Un evento tardío solo cambia la frase y solo en una tarjeta pendiente. */
export function applyApprovalExplanation(questions: Question[], id: string, summary: string): void {
  const q = questions.find((q) => q.id === id && q.state === 'pending');
  if (q?.explain) q.explain.ai_summary = summary;
}

/** Última lectura de la bandeja: hasta leerla bien no se puede decir que no hay nada. */
export type AttentionLoad = { kind: 'loading' } | { kind: 'ready' } | { kind: 'error'; message: string };

const UNSUPPORTED_REQUEST = /unknown request|unknown variant|unsupported request|not supported|no compatible request/i;

/** Un omabotd anterior no conoce `attention` (bandeja vacía); cualquier otro fallo es un error. */
export function attentionLoadFailed(error: unknown): AttentionLoad {
  const message = String(error);
  if (UNSUPPORTED_REQUEST.test(message)) {
    return { kind: 'ready' };
  }
  return { kind: 'error', message };
}

/** Un omabotd anterior no conoce una petición (p. ej. `clear_attention`). */
export function isUnsupportedRequest(error: unknown): boolean {
  return UNSUPPORTED_REQUEST.test(String(error));
}

/**
 * Avisos informativos: los que se pueden descartar de uno en uno o con «Limpiar avisos». Es la misma
 * lista que `is_informative` del daemon, sin PR listos (decisión pendiente, nunca se limpia).
 * Preguntas, aprobaciones, propuestas, sugerencias y borradores no entran.
 */
const INFORMATIVE_KINDS: ReadonlySet<string> = new Set([
  'bot_error',
  'task_failed',
  'blocked',
  'signed_out',
  'routine_failing',
  'disk_low',
  'gateway_delivery',
]);

export function isInformative(item: Pick<AttentionItem, 'kind'>): boolean {
  return INFORMATIVE_KINDS.has(item.kind);
}

/** N de «Limpiar avisos (N)»: cuántos de la bandeja se quitarían. */
export function clearableCount(items: readonly Pick<AttentionItem, 'kind'>[]): number {
  return items.filter(isInformative).length;
}

/** Lo que se dice cuando el daemon no sabe quitar avisos: el aviso se queda visible. */
export const UNSUPPORTED_DISMISS = 'Este omabotd es anterior y no sabe quitar avisos: el aviso sigue en la bandeja. Actualiza omaBOT y vuelve a intentarlo.';
export const UNSUPPORTED_CLEAR = 'Este omabotd es anterior y no sabe limpiar avisos: siguen en la bandeja. Actualiza omaBOT y vuelve a intentarlo.';
export const UNSUPPORTED_RESTORE = 'Este omabotd es anterior y no sabe deshacer la limpieza: los avisos siguen quitados. Actualiza omaBOT y vuelve a intentarlo.';

/**
 * Cabecera de «Te necesita». «Nada pendiente.» solo con la bandeja leída, conectada y vacía: ni
 * mientras carga, ni con un error, ni sin conexión, donde podría haber peticiones sin ver. Lo ya
 * leído se sigue contando, aunque no se pueda responder hasta reconectar.
 */
export function attentionSummary(count: number, load: AttentionLoad, connected: boolean): string {
  const pending = `${count} ${count === 1 ? 'cosa pendiente' : 'cosas pendientes'}`;
  if (!connected) {
    return count
      ? `${pending} · Sin conexión con omabotd: podrás responder al reconectar.`
      : 'Sin conexión con omabotd: lo pendiente vuelve al reconectar.';
  }
  if (load.kind === 'error') {
    return count ? `${pending} · No se pudo poner al día.` : 'No se pudo leer lo pendiente.';
  }
  if (load.kind === 'loading' && !count) return 'Cargando lo pendiente…';
  return count ? pending : 'Nada pendiente.';
}

/**
 * Peticiones a la vista: fuera las ya respondidas desde aquí mientras la bandeja se pone al día,
 * para no contestarlas dos veces. Las demás no se tocan.
 */
export function withoutAnswered(items: AttentionItem[], answered: ReadonlySet<string>): AttentionItem[] {
  return answered.size ? items.filter((item) => !answered.has(item.key)) : items;
}

/**
 * Respondidas que siguen sin confirmar tras leer la bandeja: las que la lectura aún trae. Las
 * demás ya están resueltas y se sueltan. Devuelve la misma lista si no cambia nada.
 */
export function reconcileAnswered(answered: string[], items: readonly AttentionItem[]): string[] {
  if (!answered.length) return answered;
  const live = new Set(items.map((item) => item.key));
  const kept = answered.filter((key) => live.has(key));
  return kept.length === answered.length ? answered : kept;
}

/** Con riesgo alto o sin clasificar, nada puede tapar la orden exacta mientras se decide. */
export function mustSeeOrder(explain: ApprovalExplain | undefined, isApproval: boolean): boolean {
  if (!explain) return isApproval;
  return !!explain.unclassified || !['low', 'medium'].includes(explain.risk ?? '');
}

/** Frase que abre la tarjeta y quién la dice, igual que `ApprovalExplain::lead` en el daemon. */
export function approvalLead(e: ApprovalExplain): { text: string; caption?: string } {
  if (e.ai_summary) return { text: e.ai_summary, caption: 'Explicación de IA, orientativa' };
  if (e.unclassified && e.description)
    return { text: e.description, caption: 'Lo dice el bot; omaBOT no lo ha comprobado' };
  return { text: e.summary };
}

/** Nombre para personas de cada tipo. */
export const KIND_LABEL: Record<string, string> = {
  approval: 'Aprobación',
  question: 'Pregunta',
  bot_error: 'Bot en error',
  signed_out: 'Sesión del motor perdida',
  task_failed: 'Tarea fallida',
  pr_ready: 'PR listo',
  proposal: 'Propuesta',
  suggestion: 'Sugerencia',
  blocked: 'Bloqueado',
  routine_failing: 'Rutina con fallos',
  draft: 'Borrador',
  disk_low: 'Poco disco',
  gateway_delivery: 'Entrega externa',
  other: 'Otro',
};

/** Un bot que acaba su turno: no es un elemento de la bandeja, pero sigue sus mismos ajustes. */
export const BOT_DONE_KIND = 'bot_done';

/** Un mensaje que llega a su hora (rutina con horario): sigue los mismos ajustes. */
export const ROUTINE_MESSAGE_KIND = 'routine_message';

/** Tipos que pueden avisar en el escritorio, con su nombre en los ajustes. */
export const NOTIFY_KINDS: { kind: string; label: string }[] = [
  { kind: 'approval', label: 'Aprobaciones' },
  { kind: 'question', label: 'Preguntas' },
  { kind: 'pr_ready', label: 'PR listos' },
  { kind: 'bot_error', label: 'Errores de bots' },
  { kind: 'signed_out', label: 'Motores sin sesión' },
  { kind: 'task_failed', label: 'Tareas fallidas' },
  { kind: 'routine_failing', label: 'Rutinas con fallos' },
  { kind: 'draft', label: 'Borradores para enviar en tu nombre' },
  { kind: 'disk_low', label: 'Poco disco' },
  { kind: 'gateway_delivery', label: 'Entrega externa' },
  { kind: 'proposal', label: 'Propuestas' },
  { kind: 'suggestion', label: 'Sugerencias de los bots' },
  { kind: BOT_DONE_KIND, label: 'Bots que terminan' },
  { kind: ROUTINE_MESSAGE_KIND, label: 'Mensajes programados' },
];

export interface NotifySettings {
  enabled: boolean;
  /** Tipos apagados (lo que no está aquí avisa). */
  off: string[];
}

export const DEFAULT_NOTIFY: NotifySettings = { enabled: true, off: ['proposal', 'suggestion'] };
const NOTIFY_KEY = 'omabot.notify';

/** Ajustes de los avisos de este equipo (localStorage; si falla, los de por defecto). */
export function loadNotifySettings(): NotifySettings {
  try {
    const raw = localStorage.getItem(NOTIFY_KEY);
    if (!raw) return { ...DEFAULT_NOTIFY, off: [...DEFAULT_NOTIFY.off] };
    const v = JSON.parse(raw);
    return {
      enabled: v?.enabled !== false,
      off: Array.isArray(v?.off) ? v.off.filter((x: unknown) => typeof x === 'string') : [...DEFAULT_NOTIFY.off],
    };
  } catch {
    return { ...DEFAULT_NOTIFY, off: [...DEFAULT_NOTIFY.off] };
  }
}

export function saveNotifySettings(s: NotifySettings) {
  try {
    localStorage.setItem(NOTIFY_KEY, JSON.stringify(s));
  } catch {
    // Sin almacenamiento: los ajustes duran lo que la ventana.
  }
}

/** Como mucho un aviso cada esto; lo que llegue entre medias se agrupa en uno. */
export const NOTIFY_INTERVAL_MS = 15_000;

/** Un aviso listo para mandar. */
export interface Notice {
  title: string;
  body: string;
  key: string;
  urgency: 'low' | 'normal' | 'critical';
  channelId?: string;
}

/** Elementos que merecen aviso: nuevos, de un tipo encendido. */
export function noticeable(fresh: AttentionItem[], settings: NotifySettings): AttentionItem[] {
  if (!settings.enabled) return [];
  // Con la ventana del navegador delante no hace falta decirle que la tiene.
  const inControl = (i: AttentionItem) => isBrowserHandoff(i) && !!i.options?.includes(MORE);
  return fresh.filter((i) => !inControl(i) && NOTIFY_KINDS.some((k) => k.kind === i.kind) && !settings.off.includes(i.kind));
}

/** Un bot que ha terminado su turno, a la espera del límite de avisos. */
export interface DoneItem {
  key: string;
  botId: string;
  channelId?: string;
}

/** Avisa de un fin de turno solo si los ajustes lo permiten y la ventana no está enfocada:
 * con la ventana delante, la respuesta ya se ve en el chat. */
export function finishedNoticeable(settings: NotifySettings, focused: boolean): boolean {
  return settings.enabled && !focused && !settings.off.includes(BOT_DONE_KIND);
}

/** Entrada de la línea de tiempo que este cálculo necesita (un subconjunto de `TimelineEntry`). */
export interface TurnEntry {
  kind: string;
  turn_id?: string;
  bot_id?: string;
  origin?: string;
  state?: string;
}

/** Sigue el origen de cada turno (el mensaje que lo abre lo dice) y devuelve el bot cuando
 * termina un turno lanzado por la persona. Los encargos entre bots, rutinas, rondas, avisos
 * del daemon o la forja no avisan. */
export class TurnOrigins {
  #byTurn = new Map<string, string>();

  /** Con una entrada de la línea de tiempo, devuelve el id del bot si su turno de persona acaba. */
  note(entry: TurnEntry): string | undefined {
    if (!entry.turn_id) return undefined;
    if (entry.kind === 'message' && entry.origin) {
      if (this.#byTurn.size > 200) this.#byTurn.clear();
      this.#byTurn.set(entry.turn_id, entry.origin);
      return undefined;
    }
    if (entry.kind === 'state' && entry.state === 'idle') {
      const origin = this.#byTurn.get(entry.turn_id);
      this.#byTurn.delete(entry.turn_id);
      return origin === 'person' && entry.bot_id ? entry.bot_id : undefined;
    }
    return undefined;
  }
}

/** Lo que un bot ha escrito a su hora, a la espera del límite de avisos. */
export interface RoutineItem extends DoneItem {
  text: string;
  run: RoutineRunLike;
}

/** Lo que este cálculo necesita de una ejecución (un subconjunto de `RoutineRun`). */
export interface RoutineRunLike {
  id: string;
  bot_id: string;
  reason?: string;
  status: string;
  report?: string;
}

/** Una rutina con horario que ha publicado un mensaje es un aviso que la persona programó,
 * también si llega tarde porque el equipo estaba suspendido (`catch_up`).
 * Sin novedades (`silent`), a mano o por un suceso del equipo, no avisa. `watching`: ya tiene
 * ese chat delante. */
export function routineNoticeable(run: RoutineRunLike, settings: NotifySettings, watching: boolean): boolean {
  return settings.enabled && !watching && !settings.off.includes(ROUTINE_MESSAGE_KIND)
    && run.status === 'ok' && (run.reason === 'schedule' || run.reason === 'catch_up') && !!run.report?.trim();
}

/** Texto del aviso de un mensaje programado: lo que dice el bot, o un resumen de varios. */
export function routineNoticeFor(items: RoutineItem[], botName: (id: string) => string): Notice | null {
  if (!items.length) return null;
  const channelId = items.every((i) => i.channelId === items[0].channelId) ? items[0].channelId : undefined;
  const base = { key: items[0].key, channelId, urgency: 'normal' as const };
  if (items.length === 1) {
    // El aviso no pinta Markdown: sin marcas de título, lista o negrita, y en una línea.
    const body = items[0].text.replace(/^\s*(?:#{1,6}|[-*>])\s+/gm, '').replace(/\*\*|__|`/g, '').replace(/\s+/g, ' ').trim();
    return { ...base, title: `omaBOT · ${botName(items[0].botId)}`, body };
  }
  const names = [...new Set(items.map((i) => botName(i.botId)))].join(', ');
  return { ...base, title: `omaBOT · ${items.length} mensajes programados`, body: names };
}

/** Texto del aviso de fin de turno: uno solo con el nombre del bot, o un resumen de varios. */
export function doneNoticeFor(items: DoneItem[], botName: (id: string) => string): Notice | null {
  if (!items.length) return null;
  const firstChannel = items[0].channelId;
  const channelId = firstChannel && items.every((i) => i.channelId === firstChannel) ? firstChannel : undefined;
  if (items.length === 1) {
    return { title: `omaBOT · ${botName(items[0].botId)} ha terminado`, body: 'Ha terminado su turno.', key: items[0].key, channelId, urgency: 'normal' };
  }
  const names = [...new Set(items.map((i) => botName(i.botId)))].join(', ');
  return { title: `omaBOT · ${items.length} bots han terminado`, body: names, key: items[0].key, channelId, urgency: 'normal' };
}

/** La prioridad alta por riesgo no equivale a una caducidad inminente. */
export const APPROVAL_SOON_MS = 60_000;

export function approvalExpiringSoon(expiry?: number, now = Date.now()): boolean {
  return expiry !== undefined && expiry > now && expiry - now <= APPROVAL_SOON_MS;
}

/** Texto del aviso: uno solo, con su título, o un resumen de varios. Los textos ya vienen
 * redactados del daemon; el lado Rust además los recorta y escapa. */
export function noticeFor(items: AttentionItem[], botName: (id?: string) => string, now = Date.now()): Notice | null {
  if (!items.length) return null;
  const firstChannel = items[0].channel_id;
  const channelId = firstChannel && items.every((i) => i.channel_id === firstChannel) ? firstChannel : undefined;
  const urgent = items.some((i) =>
    i.kind === 'approval' ? approvalExpiringSoon(i.expires_at_ms, now) : i.urgency === 'high'
  );
  if (items.length === 1) {
    const i = items[0];
    if (isBrowserHandoff(i)) {
      return { title: `omaBOT · ${botName(i.bot_id)} te necesita`, body: i.title, key: i.key, channelId, urgency: urgent ? 'critical' : 'normal' };
    }
    const who = i.bot_id ? `${botName(i.bot_id)} · ` : '';
    return {
      title: `omaBOT · ${KIND_LABEL[i.kind] ?? KIND_LABEL.other}`,
      body: `${who}${i.title}`,
      key: i.key,
      channelId,
      urgency: urgent ? 'critical' : 'normal',
    };
  }
  const kinds = [...new Set(items.map((i) => (KIND_LABEL[i.kind] ?? KIND_LABEL.other).toLowerCase()))];
  return {
    title: `omaBOT · ${items.length} cosas te necesitan`,
    body: kinds.join(', '),
    key: items[0].key,
    channelId,
    urgency: urgent ? 'critical' : 'normal',
  };
}

/** Limitador de avisos: deja pasar uno cada `interval` y acumula el resto para el siguiente. */
export class NoticeLimiter<T extends { key: string } = AttentionItem> {
  #last = -Infinity;
  #queue: T[] = [];
  #timer: ReturnType<typeof setTimeout> | null = null;

  #send: (items: T[]) => void;
  #interval: number;
  #now: () => number;

  constructor(send: (items: T[]) => void, interval = NOTIFY_INTERVAL_MS, now: () => number = Date.now) {
    this.#send = send;
    this.#interval = interval;
    this.#now = now;
  }

  push(items: T[]) {
    if (!items.length) return;
    for (const i of items) if (!this.#queue.some((q) => q.key === i.key)) this.#queue.push(i);
    const wait = this.#last + this.#interval - this.#now();
    if (wait <= 0) this.flush();
    else if (!this.#timer) this.#timer = setTimeout(() => this.flush(), wait);
  }

  /** Quita de la cola lo que ya no está pendiente. */
  retain(keys: Set<string>) {
    this.#queue = this.#queue.filter((i) => keys.has(i.key));
  }

  flush() {
    if (this.#timer) clearTimeout(this.#timer);
    this.#timer = null;
    if (!this.#queue.length) return;
    const batch = this.#queue;
    this.#queue = [];
    this.#last = this.#now();
    this.#send(batch);
  }
}

const YES = /^(s[ií]|permitir|aprobar|aprob[oó]|vale|ok|adelante|yes|allow|approve)(?=$|[\s,.!:;])/i;
const NO = /^(ahora no|no|denegar|rechazar|deny|cancelar)(?=$|[\s,.!:;])/i;

/** Respuesta de «aprobar» para una pregunta: la primera opción afirmativa que no sea la
 * segura; si no hay ninguna, la primera opción que no sea la segura. */
export function approveAnswer(item: Pick<AttentionItem, 'options'>, q?: Question): string | null {
  const options = item.options ?? q?.options ?? [];
  const safe = q?.on_expiry;
  const candidates = options.filter((o) => o !== safe && !NO.test(o));
  return candidates.find((o) => YES.test(o)) ?? candidates[0] ?? null;
}

/** Respuesta de «denegar»: la segura (con la que se resolvería al caducar) o una negativa. */
export function denyAnswer(item: AttentionItem, q?: Question): string {
  const options = item.options ?? q?.options ?? [];
  return q?.on_expiry ?? options.find((o) => NO.test(o)) ?? 'No';
}

/** Qué pasa con cada opción de una petición de permiso (#760), en palabras de quien la decide. */
export interface PermissionGuide {
  /** Quién pide permiso y para qué encargo. */
  lead: string;
  /** Las opciones que se ofrecen, con su alcance. */
  choices: { label: string; effect: string }[];
  /** Por qué no está «para esta sesión», si no se ofrece. */
  noSession?: string;
  /** Qué pasa si nadie responde a tiempo. */
  expiry?: string;
}

/**
 * Herramientas del motor dichas en palabras; el alcance va tal cual, entre comillas. Las claves,
 * en minúsculas: el Hub normaliza así acción y alcance (`normalize_approval`).
 */
const TOOL_WORDS: Record<string, (scope: string) => string> = {
  webfetch: (scope) => `abrir páginas de «${scope}»`,
  websearch: (scope) => `buscar en internet «${scope}»`,
  read: (scope) => `leer «${scope}»`,
  write: (scope) => `escribir el fichero «${scope}»`,
  edit: (scope) => `editar el fichero «${scope}»`,
  multiedit: (scope) => `editar el fichero «${scope}»`,
  notebookedit: (scope) => `editar el cuaderno «${scope}»`,
  bash: (scope) => `ejecutar la orden «${scope}»`,
};

/**
 * Lo que aprueba una petición repetible, en palabras («abrir páginas de «a.example»») y con su
 * alcance exacto: es lo que recordaría «para esta sesión». Sin traducción conocida, la acción
 * tal cual (sin `tool:`). El Hub guarda el alcance en minúsculas y compara sin distinguirlas: si
 * la petición original (`original`, p. ej. `Notas.MD`) solo difiere en eso, se dice.
 */
export function approvalInWords(approval?: Approval, original?: string): string {
  if (!approval?.action) return 'esto mismo';
  const action = approval.action.toLowerCase();
  const tool = action.startsWith('tool:') ? action.slice('tool:'.length) : undefined;
  const scope = approval.scope;
  const words = tool && scope && TOOL_WORDS[tool]
    ? TOOL_WORDS[tool](scope)
    : `${tool ? `usar ${tool}` : approval.action}${scope ? ` en «${scope}»` : ''}`;
  const caseOnly = !!scope && !!original && original !== scope && original.toLowerCase() === scope.toLowerCase();
  return caseOnly ? `${words} (la petición decía «${original}»; la sesión no distingue mayúsculas)` : words;
}

/**
 * Explicación de una aprobación para quien la ve por primera vez: qué bot (`who`) pide permiso,
 * para qué encargo (`task`) y qué hace cada opción ofrecida. Solo para aprobaciones con una
 * respuesta afirmativa clara; los traspasos del navegador, secretos y formularios llevan lo suyo.
 */
export function permissionGuide(item: AttentionItem, q: Question | undefined, who: string, task?: string, group?: ApprovalGroupSnapshot): PermissionGuide | null {
  if (item.kind !== 'approval' || !isAnswerable(item) || isBrowserHandoff(item)) return null;
  const allow = approveAnswer(item, q);
  if (!allow) return null;
  const deny = denyAnswer(item, q);
  who = citeName(who);
  if (task) task = plain(task);
  // Sin la pregunta (p. ej., al reconectar) no se sabe cuánto dura: no se promete nada.
  const once = lastsOnce(q);
  const choices = [];
  const count = group?.ids.length ?? 1;
  if (group) {
    if (item.options?.length) {
      choices.push({ label: `«${allow}${once ? ' una vez' : ''}» o «${deny}»`, effect: 'Solo respondes a la primera petición. Las demás siguen pendientes.' });
    }
    choices.push(group.groupable
      ? { label: `Aprobar las ${count} (a)`, effect: whileWorking(q) ? `Permites las ${count}. ${who} puede repetirlas, como dice cada petición, hasta que acabe lo que está haciendo.` : 'Permites la acción una vez por petición, sin guardar el permiso.' }
      : { label: 'Aprobar esta (a)', effect: whileWorking(q) ? `Permites la primera. ${who} puede repetirla, como dice la petición, hasta que acabe lo que está haciendo. Estas peticiones se aprueban de una en una.` : 'Solo permites la primera una vez. Estas peticiones se aprueban de una en una.' });
    choices.push({ label: `Denegar las ${count} (d)`, effect: `${who} recibe una negativa para cada petición del grupo.` });
  } else {
    // Las que saltan tras leer algo de fuera valen mientras dura ese trabajo, no una sola vez.
    choices.push(whileWorking(q) ? { label: allow, effect: `${who} puede hacerlo y repetirlo, como dice la petición, hasta que acabe lo que está haciendo.` }
      : !once ? { label: allow, effect: `Falta el detalle de la petición: ábrela en el chat antes de decidir para ver cuánto dura el permiso.` }
      : { label: `${allow} una vez`, effect: `${who} lo hace solo esta vez; si vuelve a pedirlo, te preguntará otra vez.` });
  }
  const detail = hasSessionDetail(item, q);
  if (item.grantable && detail) {
    choices.push({
      label: 'Permitir para esta sesión',
      effect: group
        ? `Respondes a la primera y permites a ${who} repetir esta acción con el mismo alcance en cualquier encargo hasta que lo revoques en su panel o se reinicie omabotd. Cerrar la ventana no lo quita.`
        : `${who} no volverá a pedirte permiso para ${approvalInWords(q.approval, q.explain?.request)} hasta que reinicies omaBOT. Puedes revocarlo en su panel, en «Permitido en esta sesión».`,
    });
  }
  if (!group) choices.push({ label: deny, effect: `${who} no lo hace y recibe tu negativa.` });
  const expires = item.expires_at_ms ?? q?.expires_at_ms;
  return {
    lead: group && detail
      ? `${who} pide ${count} veces permiso para ${approvalInWords(q.approval, q.explain?.request)}${task ? ` en «${task}»` : ''}.`
      : task ? `${who} pide permiso para seguir con «${task}».` : `${who} pide permiso.`,
    choices,
    // Sin detalle, «para esta sesión» no se explica ni se ofrece: el panel avisa aparte.
    noSession: item.grantable || !once ? undefined : '«Para esta sesión» no está disponible para esta petición: omaBOT preguntará cada vez.',
    expiry: expires == null
      ? undefined
      : `${group ? 'Primera petición. ' : ''}Si no respondes antes de las ${new Date(expires).toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit' })}, se responde «${deny}».`,
  };
}

/** Permiso que salta tras leer contenido de fuera (`outflow.rs`): vale para lo mismo mientras dura el turno. */
/** «Una vez» solo se dice con la pregunta delante y si de verdad es una vez. */
export function lastsOnce(q: Question | undefined): boolean {
  return !!q && !whileWorking(q);
}

/** Un dato ajeno dentro de una frase nuestra: sin comillas que la cierren ni caracteres invisibles. */
function plain(text: string): string {
  return text.replace(/[«»“”„‟"‹›]/g, "'").replace(/[\s\p{Cc}\p{Cf}]+/gu, ' ').trim();
}

/**
 * El nombre lo puede haber elegido otro bot: se cita para distinguirlo de una frase de omaBOT.
 */
export function citeName(name: string): string {
  const clean = plain(name);
  return `«${clean}»`;
}

export function whileWorking(q: Question | undefined): boolean {
  return !!q?.approval?.action.startsWith('salida:');
}

export type PermissionDecision = 'once' | 'session' | 'deny';

/** Qué ha decidido una respuesta a una aprobación; `null` si no es una de sus opciones claras. */
export function permissionDecision(item: AttentionItem, q: Question | undefined, answer: string, grant: boolean): PermissionDecision | null {
  if (item.kind !== 'approval') return null;
  if (answer === denyAnswer(item, q)) return 'deny';
  if (answer === approveAnswer(item, q)) return grant ? 'session' : 'once';
  return null;
}

/**
 * ¿Se conoce lo que concedería «para esta sesión»? Solo con el detalle de esa misma pregunta y
 * ese mismo bot, con su acción: el título de la bandeja va recortado y no dice el alcance. Sin él
 * (p. ej., `list_questions` falló al reconectar) no se concede nada para la sesión.
 */
export function hasSessionDetail(item: AttentionItem, q: Question | undefined): q is Question & { approval: Approval } {
  return !!q && q.id === item.ref_id && q.bot_id === item.bot_id && !!q.approval?.action;
}

/**
 * El resultado que se ve tras decidir un permiso: qué se ha decidido, para quién y hasta cuándo.
 * Para la sesión, lo concedido es la acción y el alcance confirmados (`approval`), no el resumen
 * (`what`), que puede ser orientativo (`caption`): el resumen va aparte, como dato.
 */
export function permissionOutcome(decision: PermissionDecision, who: string, what: string, count = 1, approval?: Approval, caption?: string, original?: string): string {
  who = citeName(who);
  what = plain(what);
  const many = count > 1 ? ` (${count} peticiones iguales)` : '';
  if (decision === 'session') {
    const said = `La petición decía «${what}»${caption ? ` (${caption})` : ''}.`;
    return `Permitido para esta sesión a ${who}: ${approvalInWords(approval, original)}. ${who} no volverá a pedirte permiso para esto, en ningún encargo, hasta que lo revoques en su panel («Permitido en esta sesión») o se reinicie omabotd; cerrar la ventana no lo quita. ${said}`;
  }
  if (decision === 'deny') return `Denegado a ${who}: «${what}»${many}. No lo hará y ya tiene tu respuesta.`;
  if (approval?.action.startsWith('salida:')) return `Permitido a ${who}, también si lo repite como decía la petición, hasta que acabe lo que está haciendo.`;
  if (!approval) return `Permitido a ${who}: «${what}»${many}.`; // Sin la pregunta no se sabe cuánto dura.
  return `Permitido una vez a ${who}: «${what}»${many}. Si vuelve a pedirlo, te preguntará otra vez.`;
}

/** ¿Se responde (pregunta o aprobación)? */
export function isAnswerable(item: AttentionItem): boolean {
  // Una petición de secreto (#340) no se responde con texto: lleva su propio campo enmascarado.
  // Un formulario (#380) tampoco con «Aprobar» o «Denegar»: lleva sus campos.
  return (
    (item.kind === 'approval' || item.kind === 'question') &&
    !!item.ref_id &&
    !isSecretRequest(item) &&
    !isFormQuestion(item)
  );
}

/** El traspaso admite solo sus botones, nunca texto ni respuestas agrupadas. */
export function isBrowserHandoff(item: AttentionItem): boolean {
  return item.source === 'browser_handoff';
}

/** Pregunta con formulario de un bot (#380): selección múltiple, pasos o campos. */
export function isFormQuestion(item: AttentionItem): boolean {
  return item.source === 'form' && !!item.ref_id;
}

/** Petición de secreto de un bot (`secret_request`, #340). */
export function isSecretRequest(item: AttentionItem): boolean {
  return item.source === 'secret_request' && !!item.ref_id;
}

/** Trozos de un texto con los caracteres ocultos que marca el daemon (`⟦U+202E⟧`, #71) aparte,
 * para resaltarlos. */
export function hiddenParts(text: string): { text: string; hidden: boolean }[] {
  return text
    .split(/(⟦[^⟧]*⟧)/)
    .filter((t) => t !== '')
    .map((t) => ({ text: t, hidden: /^⟦[^⟧]*⟧$/.test(t) }));
}

/** Clave para agrupar aprobaciones iguales (#345): acción, alcance y turno identificado. */
export function approvalGroupKey(item: AttentionItem, q?: Question): string | null {
  const turnId = q?.explain?.turn_id;
  if (
    item.kind !== 'approval' || !item.bot_id || !hasSessionDetail(item, q) || !turnId || q.explain?.unclassified ||
    !isAnswerable(item) || isBrowserHandoff(item) ||
    q.explain?.warnings?.includes('La petición está truncada; no se muestra completa')
  ) return null;
  // El alcance se normaliza en minúsculas. Dos rutas originales distintas no son la misma orden.
  return JSON.stringify([q.bot_id, turnId, item.task_id, q.approval.action, q.approval.scope, q.explain?.request, q.explain?.detail, item.options, q.on_expiry]);
}

/** Agrupa las aprobaciones pendientes iguales, en el orden de la bandeja: cada grupo va donde
 * estaba su primer elemento. */
export function groupApprovals<T extends AttentionItem>(
  items: T[],
  questionOf: (item: T) => Question | undefined,
): { lead: T; rest: T[] }[] {
  const out: { lead: T; rest: T[] }[] = [];
  const byKey = new Map<string, { lead: T; rest: T[] }>();
  for (const item of items) {
    const key = approvalGroupKey(item, questionOf(item));
    const g = key ? byKey.get(key) : undefined;
    if (g) {
      g.rest.push(item);
      continue;
    }
    const fresh = { lead: item, rest: [] as T[] };
    if (key) byKey.set(key, fresh);
    out.push(fresh);
  }
  return out;
}

/** Captura los IDs de las preguntas que ya forman una tarjeta; no incluye las que lleguen luego. */
export function approvalQuestionIds(items: AttentionItem[]): string[] {
  return items.filter((item) => item.kind === 'approval').map((item) => item.ref_id).filter((id): id is string => !!id);
}

/** Datos inmutables de una tarjeta de grupo, incluidos los nombres para avisar de respuestas omitidas. */
export interface ApprovalGroupSnapshot {
  ids: string[];
  labels: Record<string, string>;
  groupable: boolean;
}

/** El lote solo confirma lo que devuelve el daemon. La relectura dirá qué sigue pendiente. */
export function partialApprovalNotice(who: string, confirmed: number, unapplied: string[]): string {
  const labels = unapplied.map((label) => `«${plain(label)}»`).join(', ');
  who = citeName(who);
  return `${who} recibió ${confirmed} de ${confirmed + unapplied.length} respuestas. Sin confirmar: ${labels}. Puede que ya se hayan respondido, hayan caducado o sigan pendientes. Revisa la bandeja antes de repetir.`;
}

export function captureApprovalGroup(items: AttentionItem[], questionOf: (item: AttentionItem) => Question | undefined): ApprovalGroupSnapshot {
  const ids = approvalQuestionIds(items);
  const labels: Record<string, string> = {};
  for (const item of items) {
    if (item.kind === 'approval' && item.ref_id) {
      labels[item.ref_id] = `${item.title} (solicitud ${item.ref_id.slice(-8)})`;
    }
  }
  const groupable = ids.length > 1 && items.every((item) => questionOf(item)?.explain?.groupable === true);
  return { ids, labels, groupable };
}

/** Envía exactamente la selección que recibió el manejador de ratón o teclado. */
export function respondToApprovalSelection(
  ids: string[],
  labels: Record<string, string>,
  groupable: boolean,
  approve: boolean,
  answer: string,
  sendGroup: (ids: string[], answer: string) => Promise<Question[]>,
  sendOne: (id: string, answer: string, grant: boolean) => Promise<Question>,
  grant = false,
): Promise<{ answered: Question[]; unapplied: string[] }> {
  const attempted = grant || (approve && ids.length > 1 && !groupable) ? ids.slice(0, 1) : [...ids];
  if (!attempted.length) return Promise.resolve({ answered: [], unapplied: [] });
  return Promise.resolve().then(() =>
    attempted.length > 1 ? sendGroup(attempted, answer) : sendOne(attempted[0], answer, grant).then((q) => [q]),
  ).then((received) => {
    // Un acuse duplicado o ajeno no debe contar ni retirar otra tarjeta.
    const remaining = new Set(attempted);
    const answered = received.filter((q) => remaining.delete(q.id));
    return {
      answered,
      unapplied: [...remaining].map((id) => labels[id] ?? id),
    };
  }).catch((error: unknown) => {
    // Una sola: la tarjeta está delante y sigue pendiente; basta el motivo.
    const reason = String(error).replace(/^(?:Error: )+/, '').replace(/ \(BadRequest\)$/, '');
    if (attempted.length === 1 && /no se ha permitido nada|No se ha permitido nada/.test(reason)) throw new Error(reason[0].toUpperCase() + reason.slice(1));
    const pending = attempted.map((id) => `«${labels[id] ?? id}»`).join(', ');
    throw new Error(`No se pudo confirmar la respuesta; comprueba las solicitudes que pueden seguir pendientes: ${pending}. ${error}`);
  });
}

/** Avisos cuyo detalle es prosa del bot: se pinta como Markdown. El resto (comandos,
 *  registros de error) se queda en texto literal. */
const PROSE_KINDS = new Set(['pr_ready', 'proposal', 'suggestion', 'question', 'blocked']);

export function detailIsProse(item: { kind: string; detail?: string }): boolean {
  // La confirmación de un plan cita textos ajenos: tal cual, sin formato ni enlaces.
  return PROSE_KINDS.has(item.kind) && !/\(plan [0-9a-f]{8}\)\s*$/.test(item.detail ?? '');
}

/**
 * ¿Tiene ya trabajo el compositor de un chat? Texto distinto del mensaje preparado (`prompt`), una
 * respuesta a un mensaje (aunque sin texto), adjuntos o un pegado pendiente. Con trabajo, preparar
 * el mensaje lo pisaría o lo mezclaría con lo que se enviase.
 */
export function composerBusy(
  composer: { text?: string; replyTo?: string } | undefined,
  attachments: number,
  pasting: boolean,
  prompt: string,
): boolean {
  const text = composer?.text?.trim() ?? '';
  return (!!text && text !== prompt.trim()) || !!composer?.replyTo || attachments > 0 || pasting;
}

/** Título de una tarea fallida sin el «Tarea fallida: » del daemon: el tipo ya lo dice. */
export function failedTaskTitle(title: string): string {
  return title.replace(/^Tarea (fallida|parada):\s*/, '');
}

/** ¿Es una tarea que omaBOT paró porque su turno no daba señales (#1649)? Se retoma tal cual. */
export function isStalledTask(item: Pick<AttentionItem, 'kind' | 'source' | 'task_id'>): boolean {
  return item.kind === 'task_failed' && item.source === 'stuck_turn' && !!item.task_id;
}

/** Lo que cuenta «Te necesita» de una tarea fallida (#760): quién, por qué, qué queda y cómo seguir. */
export interface FailedTaskGuide {
  lead: string;
  reason: string;
  pending: string;
  next: string;
  /** Mensaje para el principal que deja preparado (sin enviar) «Pedírselo a …». */
  prompt: string;
}

const REPORT_CHARS = 300;

/** Estado de la lectura de los intentos de una tarea fallida en la conexión actual. */
export type FailedTaskRead = 'offline' | 'reading' | 'ok' | 'error';

/**
 * Guía de una tarea fallida: `who` es el bot que la tiene según la bandeja (`botId`), `coordinator`
 * el principal (sin él no hay a quién pedírselo desde aquí) y `work` su último intento conocido.
 * Ese intento solo se cuenta como el motivo si se ha leído en esta conexión (`read: 'ok'`) y es de
 * ese mismo bot: uno en caché, de antes de un corte o de otro bot (reasignada), no se presenta
 * como actual. Sin PR no hay «Retomar»: seguir es pedirle al principal que la reintente, la misma
 * tarea y no otra nueva. Que el principal recibiera el aviso no consta aquí, así que no se afirma.
 * El informe lo escribe el bot: va entre comillas, como dato.
 */
export function failedTaskGuide(
  who: string,
  botId: string | undefined,
  task: { id: string; title: string },
  coordinator: string | undefined,
  work: Pick<Dispatch, 'state' | 'attempt' | 'summary' | 'bot_id'> | undefined,
  read: FailedTaskRead,
): FailedTaskGuide {
  const current = read === 'ok' && work && (!botId || work.bot_id === botId) ? work : undefined;
  const summary = current?.summary?.replace(/\s+/g, ' ').trim() ?? '';
  const clipped = summary.length > REPORT_CHARS ? `${summary.slice(0, REPORT_CHARS - 1).trimEnd()}…` : summary;
  const reason = read === 'offline' ? 'Sin conexión: su informe se leerá al reconectar.'
    : read === 'reading' ? 'Leyendo su informe…'
    : read === 'error' ? 'No se pudo leer su informe: puedes verlo en «Ver tarea».'
    : current && (current.state === 'failed' || current.state === 'blocked') && clipped ? `Su informe del intento ${current.attempt}: «${clipped}»`
    : current?.state === 'missing' ? `En el intento ${current.attempt} terminó sin entregar informe.`
    : 'No consta su informe: puedes verlo en «Ver tarea».';
  const boss = coordinator ? `pídele a ${coordinator}` : 'pídele al bot principal';
  return {
    lead: `${who} no pudo terminar «${task.title}».`,
    reason,
    pending: 'La tarea está parada y no se reintenta sola.',
    next: `Para seguir, ${boss} que la reintente (la misma tarea, sin crear otra) o que se la encargue a otro bot.${
      coordinator ? ` «Pedírselo a ${coordinator}» deja el mensaje preparado en su chat; no se envía hasta que lo mandes.` : ''}`,
    prompt: `Vuelve a intentar la tarea «${task.title}» (${task.id}), la misma, sin crear otra. `,
  };
}
