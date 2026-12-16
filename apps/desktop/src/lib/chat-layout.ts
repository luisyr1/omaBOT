import { systemNotice } from './chat.ts';
import type { BotState, Dispatch } from './types';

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

export function followsChatEnd(scrollTop: number, clientHeight: number, scrollHeight: number) {
  return scrollHeight - scrollTop - clientHeight < 80;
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
