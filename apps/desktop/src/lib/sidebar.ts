import { excerpt } from './chat.ts';
import type { BotState, Message, PlanStep, TaskState } from './types';

/** El orden del DOM también es el de Tab. Ajustes se separa solo visualmente. */
export const RAIL_ORDER = ['chat', 'inbox', 'tasks', 'routines', 'pages', 'settings'] as const;
export type RailEntry = (typeof RAIL_ORDER)[number];

export function countOpenTasks(tasks: readonly { state: TaskState }[]): number {
  return tasks.filter(({ state }) => !['merged', 'cancelled', 'failed'].includes(state)).length;
}

export function railLabel(label: string, count?: number): string {
  return count === undefined ? label : `${label}: ${count} ${count === 1 ? 'pendiente' : 'pendientes'}`;
}

export function lastMatching<T>(items: readonly T[], predicate: (item: T) => boolean): T | undefined {
  for (let i = items.length - 1; i >= 0; i--) {
    if (predicate(items[i])) return items[i];
  }
}

export interface ChannelPreview {
  at: number;
  botId: string | null;
  text: string;
}

/** Un pase acotado: guarda vacíos confirmados, nunca fallos. */
export async function loadChannelPreviews(
  ids: readonly string[],
  active: () => boolean,
  known: (id: string) => boolean,
  load: (id: string) => Promise<Message[]>,
  save: (id: string, value: ChannelPreview) => void,
) {
  for (const id of ids) {
    if (!active()) return;
    if (known(id)) continue;
    const messages = await load(id).catch(() => null);
    if (!active()) return;
    // Abrir el canal vuelve a pedir el historial por la vía habitual.
    if (messages === null) continue;
    const last = lastMatching(messages, (m) => m.author.kind !== 'system' && !!(m.text.trim() || m.attachments?.length));
    save(id, last ? {
      at: last.created_at_ms,
      botId: last.author.kind === 'bot' ? last.author.bot_id : null,
      text: excerpt(last.text) || 'Adjunto',
    } : { at: 0, botId: null, text: '' });
  }
}

interface PreviewMessage {
  bot_id: string | null;
  created_at_ms: number;
  text: string;
  system?: boolean;
  streaming: boolean;
  attachments: readonly unknown[];
}

export function channelPreviewText(
  history: readonly PreviewMessage[],
  cached: ChannelPreview | undefined,
  botName: (id: string) => string | undefined,
): string {
  const last = lastMatching(history, (m) => !m.system && !m.streaming && !!(m.text.trim() || m.attachments.length));
  const preview = last && last.created_at_ms >= (cached?.at ?? 0)
    ? { botId: last.bot_id, text: excerpt(last.text) || 'Adjunto' }
    : cached;
  if (!preview?.text) return '';
  const author = preview.botId ? botName(preview.botId) ?? 'Bot' : 'Tú';
  return `${author}: ${preview.text}`;
}

export function turnRing(connected: boolean, state: BotState, plan?: readonly PlanStep[]) {
  if (!connected) return { state: 'offline' } as const;
  if (state === 'working' || state === 'thinking' || state === 'listening' || state === 'patrolling') {
    return {
      state: 'active',
      progress: plan?.length ? { done: plan.filter((p) => p.status === 'completed').length, total: plan.length } : undefined,
    } as const;
  }
  if (state === 'waiting_approval' || state === 'blocked') return { state: 'waiting' } as const;
  if (state === 'error') return { state: 'error' } as const;
  return { state: 'idle' } as const;
}

export function clusterLayout(count: number) {
  const extra = count > 4 ? count - 3 : 0;
  return { visible: extra ? 3 : count, extra, cells: Math.min(count, 4) };
}

export function channelLabel(name: string, members: number, unread: number): string {
  return `Canal ${name}, ${members} ${members === 1 ? 'bot' : 'bots'}, ${unread} sin leer`;
}
