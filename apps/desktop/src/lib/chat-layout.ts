import { excerpt, systemNotice } from './chat.ts';
import { handoffSettled, isHandoff } from './browser-handoff.ts';
import { approveAnswer } from './inbox.ts';
import type { BotState, Dispatch, Question } from './types';

const IN_TURN = new Set<BotState>(['listening', 'thinking', 'working', 'waiting_approval']);
export const isAwaitingBot = (state: BotState) => IN_TURN.has(state);

interface ExpectedReply {
  id: string;
  channel_id: string;
  bot_id: string | null;
  streaming: boolean;
}

export function channelWaiting(
  connected: boolean, channel: string | undefined, presentBots: readonly string[],
  messages: readonly ExpectedReply[], queue: readonly { channel_id: string; bot_id: string }[],
) {
  const present = new Set(presentBots);
  const replies: { id: string; botId: string }[] = [];
  let queued = 0;
  if (connected && channel) {
    for (const m of messages) {
      if (m.channel_id === channel && m.streaming && m.bot_id && present.has(m.bot_id)) {
        replies.push({ id: m.id, botId: m.bot_id });
      }
    }
    queued = queue.filter((item) => item.channel_id === channel && present.has(item.bot_id)).length;
  }
  return { replies, queued, visible: replies.length > 0 || queued > 0 };
}

export function orientAction(available: boolean, sending: boolean, hasText: boolean, hasAttachments: boolean) {
  if (!available || sending || hasAttachments) return null;
  return hasText ? 'send' : 'focus';
}

/** Al final del todo; menos de un píxel y medio es redondeo. */
export function followsChatEnd(scrollTop: number, clientHeight: number, scrollHeight: number) {
  return scrollHeight - scrollTop - clientHeight < 1.5;
}

export function shouldFollowChatEnd(stick: boolean, jumping: boolean) {
  return stick && !jumping;
}

/** Un despacho no lleva canal. Solo lo asociamos a General o a un directo conocido. */
export function chatDispatches(dispatches: readonly Dispatch[], direct?: string, front?: string, general = false) {
  const participant = direct ?? (general ? front : undefined);
  return participant ? dispatches.filter((d) => d.dispatched_by &&
    (d.dispatched_by === participant || d.bot_id === participant)) : [];
}

export function rememberChatDispatch(current: readonly Dispatch[], changed: Dispatch): Dispatch[] {
  return [...current.filter((d) => d.id !== changed.id), changed]
    .sort((a, b) => a.started_at_ms - b.started_at_ms || a.id.localeCompare(b.id))
    .slice(-80);
}

/** Solo el encargo en curso más reciente de cada bot puede animar su mascota. */
export function activeDispatchId(dispatches: readonly Dispatch[], botId: string | undefined) {
  if (!botId) return undefined;
  return dispatches
    .filter((dispatch) => dispatch.bot_id === botId && dispatch.state === 'running')
    .reduce<Dispatch | undefined>((latest, dispatch) =>
      !latest || dispatch.started_at_ms > latest.started_at_ms ? dispatch : latest, undefined)?.id;
}

/** Mezcla sin reordenar los mensajes ni reutilizar sus claves para eventos. */
export function chatRows<M extends { id: string; created_at_ms: number }>(
  messages: readonly M[], dispatches: readonly Dispatch[],
) {
  const rows: ({ key: string; message: M; index: number } | { key: string; dispatch: Dispatch })[] = [];
  let next = 0;
  for (const [index, message] of messages.entries()) {
    while (next < dispatches.length && dispatches[next].started_at_ms < message.created_at_ms) {
      const dispatch = dispatches[next++];
      rows.push({ key: `dispatch:${dispatch.id}`, dispatch });
    }
    rows.push({ key: message.id, message, index });
  }
  for (; next < dispatches.length; next++) {
    const dispatch = dispatches[next];
    rows.push({ key: `dispatch:${dispatch.id}`, dispatch });
  }
  return rows;
}

export function reviewNotice(head: string, body: string) {
  const notice = /^Hay revisiones nuevas en el PR #(\d+) \(/.exec(head);
  if (!notice) return null;
  const first = /^## Revisión de ([^\n]+?) \((pide cambios|comenta|aprueba)\)$/m.exec(body);
  return {
    pr: notice[1],
    reviewer: first?.[1],
    verdict: first?.[2],
  };
}

/** El canal solo sirve como respaldo para directos antiguos con dueño inequívoco. */
export function directRecipient(message: { bot_id: string | null; recipient_bot_id?: string }, channelBot?: string) {
  const recipient = message.recipient_bot_id ?? channelBot;
  return message.bot_id && message.bot_id !== recipient ? recipient : undefined;
}

/** Cabecera persistida por ask_coordinator. Solo se interpreta en avisos del sistema. */
export function questionRoute(text: string) {
  const match = /^\[omabot:question ([\da-f-]{36}) ([\da-f-]{36}) ([\da-f-]{36})\]\n/.exec(text);
  if (!match) return undefined;
  const [header, questionId, senderId, recipientId] = match;
  return { questionId, senderId, recipientId, text: text.slice(header.length) };
}

export function presentSystemNotice(text: string, retryable: boolean) {
  const notice = systemNotice(text);
  // Solo las revisiones informativas tienen una cabecera breve segura. Si hay
  // una acción o no conocemos el tipo de aviso, déjalo visible por completo.
  const review = retryable || /^## Revisión de .+ \(pide cambios\)$/m.test(notice.body)
    ? null
    : reviewNotice(notice.head, notice.body);
  return { ...notice, review };
}

/**
 * La `@` que se está escribiendo al final de `before`: dónde empieza y lo que lleva detrás. Un
 * nombre puede tener espacios o emoji («Doña Bruma», «🦊»): se sigue mientras alguno de `names`
 * empiece así. Tras un espacio final no, que es como acaba una mención ya elegida.
 */
export function mentionQuery(before: string, names: readonly string[]): { start: number; query: string } | null {
  const word = /(^|[^\p{L}\p{N}])@([\p{L}\p{N}_-]*)$/u.exec(before);
  if (word) return { start: before.length - word[2].length - 1, query: word[2] };
  const start = before.lastIndexOf('@');
  if (start < 0 || /[\p{L}\p{N}]$/u.test(before.slice(0, start))) return null;
  const query = before.slice(start + 1);
  if (/\s$/.test(query)) return null;
  const typed = foldName(query);
  return names.some((name) => foldName(name).startsWith(typed)) ? { start, query } : null;
}

const foldName = (text: string) => text.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();

export function mentionParts(text: string, names: readonly string[]) {
  if (!text.includes('@') || !names.length) return [{ text, mention: false }];
  const parts: { text: string; mention: boolean }[] = [];
  let from = 0;
  for (const match of text.matchAll(/(^|[^\p{L}\p{N}])@/gu)) {
    const start = match.index + match[1].length;
    if (start < from) continue;
    const next = text.slice(start + 1);
    const name = names.find((candidate) =>
      next.slice(0, candidate.length).toLowerCase() === candidate.toLowerCase() &&
      !/^[\p{L}\p{N}_-]/u.test(next.slice(candidate.length)));
    if (!name) continue;
    if (start > from) parts.push({ text: text.slice(from, start), mention: false });
    from = start + 1 + name.length;
    parts.push({ text: text.slice(start, from), mention: true });
  }
  if (from < text.length) parts.push({ text: text.slice(from), mention: false });
  return parts;
}
/** Guarda los finales recibidos mientras el historial de un canal está en vuelo. */
export class ChatReplySnapshots {
  #pending = new Map<string, Set<string>>();

  begin(channel: string) {
    const finished = new Set<string>();
    this.#pending.set(channel, finished);
    return finished;
  }

  finish(channel: string, ticket: Set<string>) {
    if (this.#pending.get(channel) !== ticket) return false;
    this.#pending.delete(channel);
    return true;
  }

  ended(id: string) {
    for (const ticket of this.#pending.values()) ticket.add(id);
  }

  clear() {
    this.#pending.clear();
  }
}

export function missingActiveReplies(
  active: readonly { turn_id: string; bot_id: string }[],
  finished: ReadonlySet<string>,
  messages: readonly { id: string }[],
) {
  const known = new Set(messages.map((message) => message.id));
  return active.filter(({ turn_id }) => !finished.has(turn_id) && !known.has(turn_id));
}

// ── Ritmo de lectura: días, mensajes seguidos y lo que queda por debajo ──

const JOIN_MS = 5 * 60_000;

interface RhythmMessage {
  bot_id: string | null;
  system?: boolean;
  created_at_ms: number;
  in_reply_to?: string;
  recipient_bot_id?: string;
}

type RhythmRow = { key: string; message: RhythmMessage } | { key: string; dispatch: { started_at_ms: number } };

export interface Rhythm {
  /** Primera fila de un día: lleva su separador. */
  newDay: boolean;
  /** Sigue al mensaje anterior de la misma persona o bot: sin repetir autor y más junto. */
  joined: boolean;
  /** El siguiente mensaje lo continúa. */
  followed: boolean;
}

const rowTime = (row: RhythmRow) => 'message' in row ? row.message.created_at_ms : row.dispatch.started_at_ms;

function sameDay(a: number, b: number) {
  return new Date(a).toDateString() === new Date(b).toDateString();
}

/** Qué filas abren día y cuáles van juntas. Una fila sin fecha no abre día. */
export function rowRhythm(rows: readonly RhythmRow[]): Rhythm[] {
  let day: number | undefined;
  const out = rows.map((row, i): Rhythm => {
    const time = rowTime(row);
    const newDay = time > 0 && (day === undefined || !sameDay(day, time));
    if (time > 0) day = time;
    const before = rows[i - 1];
    const joined = !newDay && !!before && 'message' in row && 'message' in before
      && !row.message.system && !before.message.system
      && row.message.bot_id === before.message.bot_id
      && !row.message.in_reply_to && !row.message.recipient_bot_id && !before.message.recipient_bot_id
      && time - rowTime(before) < JOIN_MS;
    return { newDay, joined, followed: false };
  });
  for (let i = 1; i < out.length; i++) out[i - 1].followed = out[i].joined;
  return out;
}

/** Extracto de una línea sin las marcas de Markdown. */
export function plainExcerpt(text: string, max?: number): string {
  return excerpt(text.replace(/^\s*(?:#{1,6}|>)\s+/gm, '').replace(/\*\*|`/g, ''), max);
}

/** «Hoy», «Ayer» o el día completo. */
export function dayLabel(ms: number, now = Date.now()): string {
  const yesterday = new Date(now);
  yesterday.setDate(yesterday.getDate() - 1);
  if (sameDay(ms, now)) return 'Hoy';
  if (sameDay(ms, yesterday.getTime())) return 'Ayer';
  const year = new Date(ms).getFullYear() === new Date(now).getFullYear() ? undefined : 'numeric';
  const label = new Date(ms).toLocaleDateString('es-ES', { weekday: 'long', day: 'numeric', month: 'long', year });
  return label[0].toUpperCase() + label.slice(1);
}

/** Mensajes ajenos y encargos que han llegado después de `key`; con `key` perdida, ninguno. */
export function countBelow(rows: readonly RhythmRow[], key: string | null): number {
  const from = key === null ? -1 : rows.findIndex((row) => row.key === key);
  if (from < 0) return 0;
  return rows.slice(from + 1).filter((row) => !('message' in row) || row.message.bot_id !== null || row.message.system).length;
}

/** Una pregunta ya resuelta, plegada a una línea donde estaba su tarjeta. */
export interface SettledQuestion {
  id: string;
  botId: string;
  /** Fila tras la que estaba. */
  after: string | undefined;
  what: string;
  result: string;
  tone: 'yes' | 'no' | 'done';
  /** Has devuelto el navegador: el bot se alegra un momento. */
  cheer?: boolean;
  /** Alto que tenía la tarjeta, para plegarla desde ahí. */
  height: number;
}

/**
 * Cómo se cuenta una pregunta ya resuelta. `given` es lo que se respondió en esta tarjeta; sin él
 * (respondida en otro sitio) no se inventa. De un secreto no se dice nada de lo escrito.
 */
export function settledText(
  q: Pick<Question, 'question' | 'options' | 'on_expiry'> & {
    secret?: unknown; form?: { prompt: string }; approval?: unknown; explain?: { summary: string };
  },
  given: string | undefined,
): Pick<SettledQuestion, 'what' | 'result' | 'tone' | 'cheer'> {
  if (q.secret) return { what: 'Petición de un secreto', result: 'Resuelta', tone: 'done' };
  if (isHandoff(q as Question)) return handoffSettled(q as Question, given);
  const what = q.explain?.summary ?? q.form?.prompt ?? q.question;
  if (given === undefined) return { what, result: q.form ? 'Respondida' : 'Resuelta', tone: 'done' };
  const short = given.length > 60 ? `${given.slice(0, 59)}…` : given;
  // El color solo confirma una opción de la tarjeta: un texto libre («No, para») no se interpreta.
  const tone = !q.approval || !q.options?.includes(given) ? 'done'
    : given === approveAnswer({ options: q.options }, q as Question) ? 'yes' : 'no';
  return { what, result: `Respondiste «${short}»`, tone };
}
