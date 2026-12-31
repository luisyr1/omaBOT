import type { WorkState } from './work-inbox';

export type LogseqTask = { page: string; line: number; marker: string; text: string; closed?: string | null };
export type GraphTasks = { tasks: LogseqTask[]; skipped: number; latest_journal?: string | null };

/** Conserva la selección en curso aunque se cierre y se vuelva a abrir la vista. */
export function createSelectionGate<T>() {
  let pending: Promise<T | null> | undefined;
  return {
    current: () => pending,
    start(operation: () => Promise<T | null>) {
      if (pending) return pending;
      const current = Promise.resolve().then(operation).finally(() => {
        if (pending === current) pending = undefined;
      });
      pending = current;
      return current;
    },
  };
}

export const folderSelectionGate = createSelectionGate<GraphTasks>();

/** Si falla una selección en curso, conserva la lectura de la carpeta guardada. */
export async function readAfterSelection<T>(pending: Promise<T | null> | undefined, load: () => Promise<T | null>) {
  let selectionError: unknown;
  if (pending) {
    try {
      const selected = await pending;
      if (selected !== null) return { value: selected, selectionError };
    } catch (reason) {
      selectionError = reason;
    }
  }
  return { value: await load(), selectionError };
}

/** Hay quien marca la espera con una etiqueta en vez de con el estado. */
const WAITING_TAG = /(?:^|\s)#(?:\[\[)?(?:esperando|en-espera|waiting)(?:\]\])?(?=$|[\s.,;:])/i;

const PRIORITIES = { A: 'Alta', B: 'Media', C: 'Baja' } as const;
export function taskPriority(task: LogseqTask): (typeof PRIORITIES)[keyof typeof PRIORITIES] | undefined {
  const mark = /\[#([ABC])\]/.exec(task.text)?.[1] as keyof typeof PRIORITIES | undefined;
  return mark && PRIORITIES[mark];
}
const rank = (task: LogseqTask) => 'ABC'.indexOf(/\[#([ABC])\]/.exec(task.text)?.[1] ?? '-') + 1 || 4;

export const inProgress = (task: LogseqTask) => task.marker === 'DOING' || task.marker === 'NOW';

/** Días desde la última nota diaria, si son tantos que la carpeta parece sin sincronizar. */
export function staleDays(latest?: string | null, today = new Date()): number | undefined {
  const day = closingDay(latest);
  if (day === undefined) return undefined;
  const days = Math.floor(Date.UTC(today.getFullYear(), today.getMonth(), today.getDate()) / 86400000) - day;
  return days > 7 ? days : undefined;
}

export function taskState(task: LogseqTask): WorkState {
  if (task.marker === 'DONE') return 'resolved';
  if (task.marker === 'WAITING' || WAITING_TAG.test(task.text)) return 'waiting';
  return 'pending';
}

/** Presenta las referencias de página sin su sintaxis interna. */
export function cleanTaskText(text: string): string {
  return text.replace(new RegExp(WAITING_TAG.source, 'gi'), '')
    .replace(/#\[\[([^\]]+)\]\]/g, '$1')
    .replace(/\[\[([^\]]+)\]\]/g, '$1')
    .replace(/\(\([0-9a-f-]{36}\)\)/gi, '')
    .replace(/\[#[A-C]\]/g, '')
    .replace(/\{\{(?:renderer|embed)[^}]*\}\}/gi, '')
    .replace(/ {2,}/g, ' ')
    .trim();
}

/** Solo se acepta una fecha civil válida y explícita de cierre. */
export function closingDay(value?: string | null): number | undefined {
  if (!value || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return undefined;
  const [year, month, day] = value.split('-').map(Number);
  const date = new Date(Date.UTC(year, month - 1, day));
  if (date.getUTCFullYear() !== year || date.getUTCMonth() !== month - 1 || date.getUTCDate() !== day) return undefined;
  return Math.floor(date.getTime() / 86400000);
}

/** Logseq no apunta la fecha de cierre de serie: en una nota diaria vale la de la nota; si no hay ninguna, no
 * se sabe si es de ayer o de hace años y no se enseña. */
export function recentlyClosed(task: LogseqTask, today = new Date()): boolean {
  const closed = closingDay(taskDate(task));
  if (closed === undefined) return false;
  const now = Math.floor(Date.UTC(today.getFullYear(), today.getMonth(), today.getDate()) / 86400000);
  return closed <= now && closed >= now - 29;
}

export function pageLabel(page: string): string {
  return page.replace(/^(pages|journals)\//, '').replace(/\.md$/, '').replace(/___/g, '/');
}

export function taskDate(task: LogseqTask): string | undefined {
  if (task.marker === 'DONE' && closingDay(task.closed) !== undefined) return task.closed ?? undefined;
  const date = /^journals\/(\d{4})_(\d{2})_(\d{2})\.md$/.exec(task.page);
  return date ? `${date[1]}-${date[2]}-${date[3]}` : undefined;
}

export function groupTasks(tasks: LogseqTask[], state: WorkState, query: string, groupBy: 'page' | 'date') {
  const search = query.trim().toLocaleLowerCase('es');
  const groups = new Map<string, LogseqTask[]>();
  for (const task of tasks) {
    if (taskState(task) !== state || (state === 'resolved' && !recentlyClosed(task))) continue;
    const page = pageLabel(task.page);
    if (!`${cleanTaskText(task.text)} ${page}`.toLocaleLowerCase('es').includes(search)) continue;
    const key = groupBy === 'page' ? page : taskDate(task) ?? 'Sin fecha';
    const list = groups.get(key) ?? [];
    list.push(task);
    groups.set(key, list);
  }
  for (const list of groups.values()) list.sort((a, b) => rank(a) - rank(b));
  // Por fecha, lo más nuevo arriba; por página, primero la que tiene lo más prioritario.
  return [...groups.entries()].sort(([a, one], [b, two]) => groupBy === 'date'
    ? b.localeCompare(a, 'es') : rank(one[0]) - rank(two[0]) || a.localeCompare(b, 'es'));
}
