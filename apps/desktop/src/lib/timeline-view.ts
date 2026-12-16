// Línea de tiempo por bot o por tarea (#84): la lógica sin interfaz de `ActivityPanel`.
// Filtro por tipo, fusión de páginas y entradas en vivo, duración de los turnos y la ventana
// virtual (qué filas se pintan y dónde) para que la lista siga fluida con miles de entradas.
// Sin importaciones en tiempo de ejecución: se prueba con `node --test`.

import type { TimelineEntry } from './types';

/** Tipos por los que se puede filtrar. */
export type TimelineCategory = 'message' | 'tool' | 'state' | 'task' | 'error';

/** Oculta de inmediato la foto anterior mientras Svelte procesa el cambio de destino. */
export function entriesForTarget<T>(entries: T[], loadedKey: string, targetKey: string): T[] {
  return loadedKey === targetKey ? entries : [];
}

export const CATEGORIES: TimelineCategory[] = ['message', 'tool', 'state', 'task', 'error'];

export const CATEGORY_LABELS: Record<TimelineCategory, string> = {
  message: 'Mensajes',
  tool: 'Herramientas',
  state: 'Estados',
  task: 'Tareas',
  error: 'Errores',
};

/** Tipo de una entrada para el filtro. Una herramienta con error cuenta también como error. */
export function categoriesOf(e: TimelineEntry): TimelineCategory[] {
  switch (e.kind) {
    case 'message':
      return ['message'];
    case 'tool':
      return e.is_error ? ['tool', 'error'] : ['tool'];
    case 'state':
    case 'cancelled':
      return ['state'];
    case 'task':
    case 'dispatch':
    case 'note':
      return ['task'];
    case 'error':
      return ['error'];
    default:
      return [];
  }
}

/** Entradas que pasan el filtro: alguna de sus categorías está activa y, si hace falta, `extra`. */
export function filterEntries(
  entries: TimelineEntry[],
  active: ReadonlySet<TimelineCategory>,
  extra?: (e: TimelineEntry) => boolean,
): TimelineEntry[] {
  const all = active.size === CATEGORIES.length;
  return entries.filter(
    (e) => (all || categoriesOf(e).some((c) => active.has(c))) && (!extra || extra(e)),
  );
}

/** Cuántas entradas cargadas hay de cada tipo. */
export function countByCategory(entries: TimelineEntry[]): Record<TimelineCategory, number> {
  const counts = { message: 0, tool: 0, state: 0, task: 0, error: 0 };
  for (const e of entries) for (const c of categoriesOf(e)) counts[c]++;
  return counts;
}

/** Revisión de una entrada (0 si el daemon no la manda). */
export const revOf = (e: TimelineEntry): number => e.rev ?? 0;

/**
 * Inserta o actualiza `e` en `entries` (ordenadas por `id`), sin duplicar. Una versión de
 * revisión menor que la que ya hay no la sustituye (un evento viejo entregado tarde); con la
 * misma revisión, gana `e`. Muta el array y devuelve si la entrada es nueva.
 */
export function upsertEntry(entries: TimelineEntry[], e: TimelineEntry): boolean {
  const last = entries[entries.length - 1];
  if (!last || e.id > last.id) {
    entries.push(e);
    return true;
  }
  // Búsqueda binaria: las actualizaciones en vivo suelen tocar las últimas.
  let lo = 0;
  let hi = entries.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (entries[mid].id < e.id) lo = mid + 1;
    else hi = mid;
  }
  if (entries[lo]?.id === e.id) {
    if (revOf(e) >= revOf(entries[lo])) entries[lo] = e;
    return false;
  }
  // Las nuevas casi siempre van al final (caso de arriba); en medio, una inserción.
  entries.splice(lo, 0, e);
  return true;
}

/** Posición de `id` en `entries` (ordenadas), o -1. */
function indexOf(entries: TimelineEntry[], id: number): number {
  let lo = 0;
  let hi = entries.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (entries[mid].id < id) lo = mid + 1;
    else hi = mid;
  }
  return entries[lo]?.id === id ? lo : -1;
}

/**
 * Une una página de entradas anteriores con las cargadas, ordenadas y sin duplicados. Si se
 * solapa con lo cargado, gana la versión de **revisión mayor** (`rev`, la asigna el daemon),
 * venga de la página o de lo recibido en vivo. Solo con la misma revisión (daemons
 * anteriores, sin `rev`) decide el orden: gana la página (puede traer un resultado cuyo
 * evento se perdió, p. ej. en una desconexión) salvo las entradas de `liveDuring`, recibidas
 * en vivo mientras la petición estaba en curso.
 */
export function mergeOlder(
  older: TimelineEntry[],
  current: TimelineEntry[],
  liveDuring: ReadonlySet<number> = new Set(),
): TimelineEntry[] {
  const first = current[0]?.id;
  const head = older.filter((e) => first === undefined || e.id < first).sort((a, b) => a.id - b.id);
  const out = head.length ? head.concat(current) : current.slice();
  for (const e of older) {
    if (first === undefined || e.id < first) continue;
    const i = indexOf(out, e.id);
    if (i >= 0) {
      const mine = revOf(out[i]);
      if (revOf(e) < mine) continue;
      if (revOf(e) === mine && liveDuring.has(e.id)) continue;
    }
    upsertEntry(out, e);
  }
  return out;
}

/**
 * Aplica una tanda de entradas en vivo con una sola copia del historial (no una por
 * entrada). Dentro de la tanda, la última versión de cada entrada gana.
 */
export function applyLive(entries: TimelineEntry[], batch: TimelineEntry[]): TimelineEntry[] {
  if (!batch.length) return entries;
  const out = entries.slice();
  for (const e of batch) upsertEntry(out, e);
  return out;
}

/**
 * Entradas cargadas, cola en vivo y peticiones de página en curso, reconciliadas sin
 * retrocesos (#84). Las entradas en vivo esperan en la cola hasta el siguiente fotograma
 * (`flush`). Al lanzar una petición (`begin`) se vacía antes la cola: todo lo anterior queda
 * aplicado y lo que llegue mientras tanto es más nuevo que la foto de la página. Al llegar la
 * respuesta (`page`), solo las entradas recibidas durante la petición ganan a la página; las
 * que aún esperan en la cola se aplican después y también ganan.
 */
export class TimelineSync {
  entries: TimelineEntry[] = [];
  #pending: TimelineEntry[] = [];
  #inFlight = new Set<Set<number>>();

  /** Llega una entrada en vivo: a la cola, y apuntada en cada petición en curso. */
  live(e: TimelineEntry): void {
    for (const seen of this.#inFlight) seen.add(e.id);
    this.#pending.push(e);
  }

  /** ¿Hay algo en la cola? */
  get dirty(): boolean {
    return this.#pending.length > 0;
  }

  /** Aplica la cola (una copia por tanda). Devuelve si ha cambiado algo. */
  flush(): boolean {
    if (!this.#pending.length) return false;
    const batch = this.#pending;
    this.#pending = [];
    this.entries = applyLive(this.entries, batch);
    return true;
  }

  /** Empieza una petición de página. Antes, aplica la cola. */
  begin(): Set<number> {
    this.flush();
    const seen = new Set<number>();
    this.#inFlight.add(seen);
    return seen;
  }

  /** Fusiona la respuesta de la petición `seen`. */
  page(seen: Set<number>, older: TimelineEntry[]): void {
    this.#inFlight.delete(seen);
    this.entries = mergeOlder(older, this.entries, seen);
  }

  /** La petición `seen` ha fallado o ya no interesa. */
  abandon(seen: Set<number>): void {
    this.#inFlight.delete(seen);
  }

  /** Empieza de cero (otra tarea u otro bot). */
  reset(): void {
    this.entries = [];
    this.#pending = [];
    this.#inFlight.clear();
  }
}

/** Duración de cada turno: de su primera a su última entrada cargada (en ms). */
export function turnDurations(entries: TimelineEntry[]): Map<string, number> {
  const span = new Map<string, [number, number]>();
  for (const e of entries) {
    if (!e.turn_id) continue;
    const s = span.get(e.turn_id);
    if (!s) span.set(e.turn_id, [e.ts_ms, e.ts_ms]);
    else {
      if (e.ts_ms < s[0]) s[0] = e.ts_ms;
      if (e.ts_ms > s[1]) s[1] = e.ts_ms;
    }
  }
  const out = new Map<string, number>();
  for (const [turn, [a, b]] of span) out.set(turn, b - a);
  return out;
}

/** ¿La entrada `i` de `list` abre un turno distinto del de la anterior? */
export function startsTurn(list: TimelineEntry[], i: number): boolean {
  const e = list[i];
  const prev = list[i - 1];
  return !!prev && !!e?.turn_id && e.turn_id !== prev.turn_id;
}

/** Texto largo que se muestra plegado (y se puede desplegar). */
export function isLong(text: string | undefined, maxChars = 480, maxLines = 6): boolean {
  if (!text) return false;
  if (text.length > maxChars) return true;
  let lines = 1;
  for (let i = 0; i < text.length; i++) if (text.charCodeAt(i) === 10 && ++lines > maxLines) return true;
  return false;
}

// --- Ventana virtual -------------------------------------------------------------------

/** Posición de cada fila: `offsets[i]` es donde empieza la fila `i`; `total`, el alto entero. */
export interface Layout {
  offsets: Float64Array;
  total: number;
}

/** Calcula la posición de las filas con el alto medido de cada una o una estimación. */
export function layout(count: number, heightOf: (i: number) => number): Layout {
  const offsets = new Float64Array(count + 1);
  for (let i = 0; i < count; i++) offsets[i + 1] = offsets[i] + heightOf(i);
  return { offsets, total: offsets[count] };
}

/** Primera fila cuyo final queda por debajo de `y`. */
export function indexAt(l: Layout, y: number): number {
  const n = l.offsets.length - 1;
  if (n <= 0) return 0;
  let lo = 0;
  let hi = n - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (l.offsets[mid + 1] <= y) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export interface Window {
  /** Primera fila que se pinta. */
  start: number;
  /** Una más que la última que se pinta. */
  end: number;
  /** Desplazamiento de la primera fila pintada. */
  top: number;
}

/**
 * Filas que se pintan para un scroll y un alto de vista: las visibles más `overscan` por
 * cada lado. Con miles de entradas se pintan unas pocas decenas.
 */
export function visibleWindow(l: Layout, scrollTop: number, viewport: number, overscan = 6): Window {
  const n = l.offsets.length - 1;
  if (n <= 0) return { start: 0, end: 0, top: 0 };
  const first = indexAt(l, Math.max(0, scrollTop));
  const last = indexAt(l, Math.max(0, scrollTop + Math.max(viewport, 1)));
  const start = Math.max(0, first - overscan);
  const end = Math.min(n, last + 1 + overscan);
  return { start, end, top: l.offsets[start] };
}

/** Ancla para no mover la vista: qué fila está arriba y a cuánto del borde. */
export interface Anchor {
  id: number;
  delta: number;
}

/** Ancla de la vista actual: la primera fila visible y su distancia al borde superior. */
export function anchorAt(list: TimelineEntry[], l: Layout, scrollTop: number): Anchor | null {
  if (!list.length) return null;
  const i = indexAt(l, scrollTop);
  return { id: list[i].id, delta: scrollTop - l.offsets[i] };
}

/**
 * Scroll que deja el ancla donde estaba tras cambiar la lista (página anterior, filtro,
 * medidas nuevas). Si la fila ya no está, la más cercana en `id`.
 */
export function scrollForAnchor(list: TimelineEntry[], l: Layout, anchor: Anchor): number {
  if (!list.length) return 0;
  let lo = 0;
  let hi = list.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (list[mid].id < anchor.id) lo = mid + 1;
    else hi = mid;
  }
  const exact = list[lo].id === anchor.id;
  return Math.max(0, l.offsets[lo] + (exact ? anchor.delta : 0));
}

/** Alto estimado de una fila aún sin medir, según su tipo. */
export function estimateHeight(e: TimelineEntry): number {
  switch (e.kind) {
    case 'message':
      return isLong(e.text) ? 190 : 74;
    case 'tool':
      return 44;
    case 'state':
    case 'cancelled':
      return 28;
    case 'error':
      return 60;
    default:
      return 64;
  }
}
