/** Modelo local de la bandeja de trabajo (#909), sin red ni integración con buzones. */

export type WorkState = 'pending' | 'waiting' | 'resolved';
export type WorkPriority = 'low' | 'normal' | 'high';

export interface WorkMessage {
  id: string;
  accountId: string;
  threadId: string;
  subject: string;
  sender: string;
  receivedAt: number;
  body: string;
  direction: 'incoming' | 'outgoing';
  automated?: boolean;
}

export interface WorkDraft {
  text: string;
  /** Una respuesta nueva llegó después de preparar este texto. */
  needsReview: boolean;
}

export interface WorkThread {
  key: string;
  accountId: string;
  threadId: string;
  subject: string;
  messageIds: string[];
  state: WorkState;
  reason: string;
  quoteMessageId?: string;
  nextAction: string;
  priority: WorkPriority;
  /** Los plazos inferidos siempre son propuestas, nunca compromisos confirmados. */
  proposedDueAt?: number;
  followUpAt?: number;
  draft?: WorkDraft;
  untrusted: boolean;
}

export interface WorkInbox {
  messages: WorkMessage[];
  threads: WorkThread[];
}

export const EMPTY_WORK_INBOX: WorkInbox = { messages: [], threads: [] };

/** Proyecta los borradores antiguos sin enseñar mensajes de demostración. */
export function visibleLocalThreads(inbox: WorkInbox): WorkThread[] {
  const isDemo = (id: string) => /^demo-(?:[1-9]|10)$/.test(id);
  return inbox.threads.filter(thread => thread.draft || thread.messageIds.some(id => !isDemo(id)))
    .map(thread => {
      const messageIds = thread.messageIds.filter(id => !isDemo(id));
      if (messageIds.length) return { ...thread, messageIds, quoteMessageId: thread.quoteMessageId && !isDemo(thread.quoteMessageId) ? thread.quoteMessageId : undefined };
      return { ...thread, subject: 'Borrador conservado', accountId: 'Borrador local', messageIds: [], reason: 'Borrador guardado anteriormente', nextAction: 'Revisa tu borrador', quoteMessageId: undefined, proposedDueAt: undefined, untrusted: false };
    });
}

/** Distingue cuentas aunque reutilicen el mismo identificador de hilo o asunto. */
export function workThreadKey(accountId: string, threadId: string): string {
  return JSON.stringify([accountId, threadId]);
}

/** Contenido que intenta sacar información del hilo: se conserva marcado, nunca se ejecuta. */
export function containsUntrustedRequest(text: string): boolean {
  return /(?:reenv[ií]a|env[ií]a|comparte|adjunta|remite)[\s\S]{0,80}(?:datos|contraseñ|credencial|c[oó]digo|documento|archivo|informaci[oó]n)/iu.test(text);
}

/** Inferencia deliberadamente limitada a días de semana explícitos y siempre marcada como propuesta. */
export function inferProposedDueAt(text: string, receivedAt: number): number | undefined {
  const weekday = /\b(?:antes del? |para el? |este )?(lunes|martes|mi[eé]rcoles|jueves|viernes|s[aá]bado|domingo)\b/iu.exec(text)?.[1]?.toLocaleLowerCase('es');
  if (!weekday) return undefined;
  const days = ['domingo', 'lunes', 'martes', 'miércoles', 'jueves', 'viernes', 'sábado'];
  const normalize = (value: string) => value.normalize('NFD').replace(/[\u0300-\u036f]/g, '');
  const target = days.findIndex((day) => normalize(day) === normalize(weekday));
  if (target < 0) return undefined;
  const date = new Date(receivedAt);
  const delta = (target - date.getUTCDay() + 7) % 7 || 7;
  date.setUTCDate(date.getUTCDate() + delta);
  date.setUTCHours(23, 59, 59, 999);
  return date.getTime();
}

/** Añade un lote de forma idempotente y convierte las respuestas entrantes en revisión del borrador. */
export function ingestMessages(inbox: WorkInbox, batch: readonly WorkMessage[]): WorkInbox {
  const messages = [...inbox.messages];
  const seen = new Set(messages.map((message) => workMessageKey(message.accountId, message.id)));
  const threads: WorkThread[] = inbox.threads.map((thread) => ({ ...thread, messageIds: [...thread.messageIds], draft: thread.draft && { ...thread.draft } }));
  const byKey = new Map(threads.map((thread) => [thread.key, thread]));

  for (const incoming of batch) {
    const messageKey = workMessageKey(incoming.accountId, incoming.id);
    if (seen.has(messageKey)) continue;
    seen.add(messageKey);
    const message = { ...incoming };
    messages.push(message);
    const key = workThreadKey(message.accountId, message.threadId);
    let thread: WorkThread | undefined = byKey.get(key);
    if (!thread) {
      thread = {
        key,
        accountId: message.accountId,
        threadId: message.threadId,
        subject: message.subject,
        messageIds: [],
        state: message.direction === 'incoming' && !message.automated ? 'pending' : 'resolved',
        reason: message.automated ? 'Aviso automático' : 'Mensaje nuevo',
        quoteMessageId: message.direction === 'incoming' ? message.id : undefined,
        nextAction: message.direction === 'incoming' ? 'Revisar el mensaje y decidir si responder' : 'Sin acción pendiente',
        priority: 'normal',
        proposedDueAt: message.direction === 'incoming' ? inferProposedDueAt(message.body, message.receivedAt) : undefined,
        untrusted: false,
      };
      threads.push(thread);
      byKey.set(key, thread);
    }
    if (!thread) continue;
    thread.messageIds.push(message.id);
    if (message.direction === 'incoming') {
      thread.quoteMessageId = message.id;
      thread.proposedDueAt ??= inferProposedDueAt(message.body, message.receivedAt);
      if (!message.automated) {
        thread.state = 'pending';
        thread.untrusted ||= containsUntrustedRequest(message.body);
        if (thread.draft) thread.draft.needsReview = true;
        delete thread.followUpAt;
      }
      if (message.automated) thread.reason = 'Aviso automático';
    }
  }
  return { messages, threads };
}

/** Los proveedores suelen reutilizar IDs de mensaje entre cuentas distintas. */
function workMessageKey(accountId: string, messageId: string): string {
  return JSON.stringify([accountId, messageId]);
}

export function setThreadState(inbox: WorkInbox, key: string, state: WorkState): WorkInbox {
  return replaceThread(inbox, key, (thread) => ({
    ...thread,
    state,
    ...(state === 'waiting' ? {} : { followUpAt: undefined }),
  }));
}

export function setThreadPriority(inbox: WorkInbox, key: string, priority: WorkPriority): WorkInbox {
  return replaceThread(inbox, key, (thread) => ({ ...thread, priority }));
}

export function saveLocalDraft(inbox: WorkInbox, key: string, text: string): WorkInbox {
  return replaceThread(inbox, key, (thread) => ({ ...thread, draft: { text, needsReview: false } }));
}

export function discardLocalDraft(inbox: WorkInbox, key: string): WorkInbox {
  return replaceThread(inbox, key, (thread) => ({ ...thread, draft: undefined }));
}

function replaceThread(inbox: WorkInbox, key: string, update: (thread: WorkThread) => WorkThread): WorkInbox {
  let found = false;
  const threads = inbox.threads.map((thread) => {
    if (thread.key !== key) return thread;
    found = true;
    return update(thread);
  });
  return found ? { ...inbox, threads } : inbox;
}

/** Adaptador de persistencia local: la app puede pasar localStorage o almacenamiento de prueba. */
export interface LocalWorkStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export const WORK_INBOX_STORAGE_KEY = 'omabot.work-inbox.v1';

export function loadWorkInbox(storage: LocalWorkStorage): WorkInbox {
  try {
    const parsed: unknown = JSON.parse(storage.getItem(WORK_INBOX_STORAGE_KEY) ?? 'null');
    if (!isWorkInbox(parsed)) return EMPTY_WORK_INBOX;
    return parsed;
  } catch {
    return EMPTY_WORK_INBOX;
  }
}

export function saveWorkInbox(storage: LocalWorkStorage, inbox: WorkInbox): void {
  storage.setItem(WORK_INBOX_STORAGE_KEY, JSON.stringify(inbox));
}

function isWorkInbox(value: unknown): value is WorkInbox {
  if (!value || typeof value !== 'object') return false;
  const candidate = value as Partial<WorkInbox>;
  return Array.isArray(candidate.messages) && Array.isArray(candidate.threads)
    && candidate.messages.every((message) => message && typeof message.id === 'string')
    && candidate.threads.every((thread) => thread && typeof thread.key === 'string'
      && ['pending', 'waiting', 'resolved'].includes(thread.state ?? '')
      && Array.isArray(thread.messageIds));
}
