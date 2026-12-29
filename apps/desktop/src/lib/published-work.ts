/** Datos de work_inbox.rs para el cliente de la bandeja. */
import type { PublishedWorkInbox, PublishedWorkInboxItem, WorkInboxSource } from './types';

export type PublishedItem = PublishedWorkInboxItem;
export type PublishedInbox = PublishedWorkInbox;
export type PublishedSource = WorkInboxSource;
export type PublishedState = PublishedItem['state'];
type PublishedPriority = PublishedItem['priority'];

/** Un omabotd anterior no conoce la petición: no hay listas de bots, y no es un fallo. */
const OLD_DAEMON = /unknown request|unknown variant|unsupported request|not supported|no compatible request/i;

/** Conserva los datos visibles durante cada actualización; invalida toda respuesta anterior. */
export class PublishedWorkLoader {
  private generation = 0;
  private connected = false;
  private revisions = new Map<string, number>();
  private list: () => Promise<PublishedSource[]>;
  private get: (id: string) => Promise<PublishedInbox | null>;
  private publish: (sources: PublishedSource[], inboxes: Record<string, PublishedInbox>, error: boolean) => void;
  constructor(
    list: () => Promise<PublishedSource[]>,
    get: (id: string) => Promise<PublishedInbox | null>,
    publish: (sources: PublishedSource[], inboxes: Record<string, PublishedInbox>, error: boolean) => void,
  ) { this.list = list; this.get = get; this.publish = publish; }

  setConnected(connected: boolean): void {
    this.connected = connected;
    this.generation++;
    if (!connected) this.revisions.clear();
    if (connected) void this.refresh();
  }

  updated(botId: string, revision: number): void {
    if (!this.connected) return;
    this.revisions.set(botId, Math.max(revision, this.revisions.get(botId) ?? revision));
    void this.refresh();
  }

  /** El bot ya no existe: su lista tampoco, y lo que se estuviera leyendo ya no vale. */
  removed(botId: string): void {
    this.revisions.delete(botId);
    void this.refresh();
  }

  async refresh(): Promise<void> {
    if (!this.connected) return;
    const generation = ++this.generation;
    try {
      const listed = await this.list();
      const sources = [...new Map(listed.map((source) => [source.bot_id, source])).values()];
      if (!this.connected || generation !== this.generation) return;
      for (const [botId, revision] of this.revisions) {
        if (!sources.some((source) => source.bot_id === botId && source.revision >= revision)) throw new Error('Revisión aún no disponible');
      }
      const inboxes = await Promise.all(sources.map((source) => this.get(source.bot_id)));
      if (!this.connected || generation !== this.generation) return;
      const current: Record<string, PublishedInbox> = {};
      for (let i = 0; i < sources.length; i++) {
        const inbox = inboxes[i];
        if (inbox && (inbox.bot_id !== sources[i].bot_id || inbox.revision < sources[i].revision)) throw new Error('Respuesta obsoleta');
        if (inbox) current[inbox.bot_id] = inbox;
      }
      this.revisions.clear();
      this.publish(sources, current, false);
    } catch (reason) {
      if (!this.connected || generation !== this.generation) return;
      this.publish([], {}, !OLD_DAEMON.test(reason instanceof Error ? reason.message : String(reason)));
    }
  }

  dispose(): void { this.connected = false; this.generation++; }
}

export function safePublishedUrl(value: string | null | undefined): { url: string; domain: string } | null {
  if (!value) return null;
  try {
    const url = new URL(value);
    if (!['http:', 'https:'].includes(url.protocol) || !url.hostname || url.username || url.password) return null;
    return { url: url.href, domain: url.host };
  } catch { return null; }
}

export function filterPublishedItems(items: readonly PublishedItem[], state: PublishedState, search: string): PublishedItem[] {
  const query = search.trim().toLocaleLowerCase('es');
  return items.filter((item) => item.state === state && (!query || [item.title, item.group, item.detail]
    .some((value) => value?.toLocaleLowerCase('es').includes(query))));
}

const RANK: Record<PublishedPriority, number> = { high: 0, normal: 1, low: 2 };

/** Por grupo, en el orden que dio el bot; dentro y entre grupos, primero lo prioritario. */
export function groupPublishedItems(items: readonly PublishedItem[], state: PublishedState, search: string): [string, PublishedItem[]][] {
  const groups = new Map<string, PublishedItem[]>();
  for (const item of filterPublishedItems(items, state, search)) {
    const group = item.group?.trim() ?? '';
    groups.set(group, [...groups.get(group) ?? [], item]);
  }
  for (const list of groups.values()) list.sort((a, b) => RANK[a.priority] - RANK[b.priority]);
  return [...groups.entries()].sort(([, a], [, b]) => RANK[a[0].priority] - RANK[b[0].priority]);
}

/** Una fecha ISO se lee como fecha; lo demás, tal cual lo escribió el bot. */
export function publishedDate(value: string): string {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) return value;
  const date = new Date(`${value}T12:00:00`);
  // «30 de febrero» se correría a marzo: mejor lo que puso el bot.
  const [year, month, day] = value.split('-').map(Number);
  const real = date.getFullYear() === year && date.getMonth() === month - 1 && date.getDate() === day;
  return !real ? value : date.toLocaleDateString('es', { day: 'numeric', month: 'long', year: 'numeric' });
}
