// Tareas: columnas del tablero, nombres y colores de los estados y enlaces a la forja.

import { translate, type Language } from './i18n-core.ts';
import type { Dispatch, MergeReadiness, Plugin, Task, TaskBot, TaskState, TimelinePage } from './types';

/** Estado de una tarea en castellano (como `TaskState::label` del daemon). */
export const TASK_LABELS: Record<TaskState, string> = {
  pending: translate('tasks.state.pending', 'es'),
  assigned: translate('tasks.state.assigned', 'es'),
  in_progress: translate('tasks.state.in_progress', 'es'),
  pr_open: translate('tasks.state.pr_open', 'es'),
  in_review: translate('tasks.state.in_review', 'es'),
  changes_requested: translate('tasks.state.changes_requested', 'es'),
  awaiting_merge: translate('tasks.state.awaiting_merge', 'es'),
  stopped: translate('tasks.state.stopped', 'es'),
  merged: translate('tasks.state.merged', 'es'),
  cancelled: translate('tasks.state.cancelled', 'es'),
  failed: translate('tasks.state.failed', 'es'),
};

/** Qué ocurre después de cada estado, en lenguaje visible para la primera tarea. */
export const TASK_GUIDANCE: Record<TaskState, string> = {
  pending: translate('tasks.guidance.pending', 'es'),
  assigned: translate('tasks.guidance.assigned', 'es'),
  in_progress: translate('tasks.guidance.in_progress', 'es'),
  pr_open: translate('tasks.guidance.pr_open', 'es'),
  in_review: translate('tasks.guidance.in_review', 'es'),
  changes_requested: translate('tasks.guidance.changes_requested', 'es'),
  awaiting_merge: translate('tasks.guidance.awaiting_merge', 'es'),
  stopped: translate('tasks.guidance.stopped', 'es'),
  merged: translate('tasks.guidance.merged', 'es'),
  cancelled: translate('tasks.guidance.cancelled', 'es'),
  failed: translate('tasks.guidance.failed', 'es'),
};

/** Color de cada estado en la piel activa. */
export const TASK_COLORS: Record<TaskState, string> = {
  pending: 'var(--muted)',
  assigned: 'var(--cyan)',
  in_progress: 'var(--purple)',
  pr_open: 'var(--blue)',
  in_review: 'var(--blue)',
  changes_requested: 'var(--orange)',
  awaiting_merge: 'var(--yellow)',
  stopped: 'var(--yellow)',
  merged: 'var(--green)',
  cancelled: 'var(--muted)',
  failed: 'var(--red)',
};

/** La parada sigue visible entre las tareas en curso, con su propio estado. */
export const COLUMNS: { id: string; title: string; states: TaskState[]; closed?: boolean }[] = [
  { id: 'todo', title: 'Por hacer', states: ['pending', 'assigned'] },
  { id: 'doing', title: 'En marcha', states: ['in_progress', 'stopped', 'pr_open', 'in_review', 'changes_requested'] },
  { id: 'merge', title: 'Lista para aprobar', states: ['awaiting_merge'] },
  { id: 'done', title: 'Terminadas', states: ['merged'], closed: true },
];

export const CLOSED_PAGE = 20;

/** Límites del día civil local, también cuando el cambio horario altera su duración. */
export function localDayBounds(now = new Date()) {
  const start = new Date(now);
  start.setHours(0, 0, 0, 0);
  const end = new Date(start);
  end.setDate(end.getDate() + 1);
  return { start: start.getTime(), end: end.getTime() };
}

/** Cuenta solo cierres verificables; una lectura caducada deja de pedir páginas y tareas. */
export async function countFinishedToday(
  tasks: readonly Task[], start: number, end: number,
  reads: {
    current: () => boolean;
    timeline: (id: string, before?: number) => Promise<TimelinePage>;
    work: (id: string) => Promise<Pick<Dispatch, 'state' | 'ended_at_ms'> | undefined>;
  },
) {
  const candidates = tasks.filter(t => (t.state === 'merged' && t.updated_at_ms >= start) || openWithoutPr(t));
  let count = 0;
  let incomplete = false;
  let cursor = 0;
  const inDay = (ms: number) => ms >= start && ms < end;
  async function worker() {
    while (reads.current() && cursor < candidates.length) {
      const task = candidates[cursor++];
      try {
        if (task.state === 'merged') {
          let before: number | undefined;
          let transition: number | undefined;
          do {
            if (!reads.current()) return;
            const page = await reads.timeline(task.id, before);
            if (!reads.current()) return;
            const entry = page.entries.find(e => e.kind === 'task' && e.state === 'merged' && e.from && e.from !== 'merged');
            if (entry) { transition = entry.ts_ms; break; }
            before = page.next_before;
          } while (before !== undefined);
          if (transition === undefined) incomplete = true;
          else if (inDay(transition)) count++;
        } else {
          if (!reads.current()) return;
          const work = await reads.work(task.id);
          if (!reads.current()) return;
          if (!work) incomplete = true;
          else if (work.state === 'done') {
            if (work.ended_at_ms === undefined) incomplete = true;
            else if (inDay(work.ended_at_ms)) count++;
          }
        }
      } catch {
        if (!reads.current()) return;
        incomplete = true;
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(4, candidates.length) }, () => worker()));
  return reads.current() ? { count, incomplete } : undefined;
}

/** Conserva los mensajes que devuelve Tauri/WebSocket y usa una guía si no hay detalle. */
export function taskActionFailureMessage(error: unknown, language: Language = 'es'): string {
  if (typeof error === 'string' && error.trim()) return error;
  if (error instanceof Error && error.message.trim()) return error.message;
  return translate('tasks.checkState', language);
}

export function taskBoardColumn(state: string) {
  return COLUMNS.find((column) => column.states.some((known) => known === state))?.id ?? 'other';
}

/**
 * Último intento de trabajo (no de revisión) de una tarea entre las listas dadas. Si un intento
 * aparece en varias, vale la copia de la última lista (los eventos en vivo), salvo que siga
 * `running` y otra ya lo dé por terminado: un intento no vuelve a estar en marcha, así que la
 * copia antigua de un evento perdido durante un corte no tapa el informe leído al reconectar.
 */
export function latestWorkDispatch(taskId: string, ...lists: readonly (readonly Dispatch[] | undefined)[]) {
  const byId = new Map<string, Dispatch>();
  for (const list of lists) {
    for (const d of list ?? []) {
      if (d.task_id !== taskId || d.kind === 'review') continue;
      const known = byId.get(d.id);
      if (known && known.state !== 'running' && d.state === 'running') continue;
      byId.set(d.id, d);
    }
  }
  return [...byId.values()].reduce<Dispatch | undefined>((latest, d) =>
    !latest || d.attempt > latest.attempt || (d.attempt === latest.attempt && d.started_at_ms > latest.started_at_ms)
      ? d : latest, undefined);
}

/** Solo se atribuye trabajo actual con una lectura o evento de la conexión vigente. */
export function runningTaskForBot(
  tasks: readonly Task[], botId: string,
  workOf: (taskId: string) => Dispatch | undefined,
  isFresh: (taskId: string, dispatchId: string) => boolean,
) {
  const matches = tasks.filter(task => {
    if (['merged', 'cancelled', 'failed'].includes(task.state)) return false;
    const work = workOf(task.id);
    return work?.bot_id === botId && work.state === 'running' && isFresh(task.id, work.id);
  });
  return matches.length === 1 ? matches[0] : undefined;
}

/** Estado del intento en el chat y en el resultado de la tarea. */
export const DISPATCH_LABELS: Record<Dispatch['state'], string> = {
  running: 'En curso', done: 'Terminado', blocked: 'Bloqueado', failed: 'Fallido',
  missing: 'Sin informe', cancelled: 'Cancelado',
};

/**
 * Sin PR, el daemon deja la tarea «en curso» aunque el bot ya haya entregado su informe (`merged`
 * exige un PR): la tarjeta lo dice con el estado del último intento en vez de «trabajando».
 */
const DELIVERED = {
  seen: 'var(--green)',
  blocked: 'var(--yellow)',
  unseen: 'var(--yellow)',
};

/** Tarea sin PR todavía en manos de un bot: el daemon la deja así aunque ya entregara informe. */
export function openWithoutPr(task: Pick<Task, 'state' | 'pr_number'>) {
  return !task.pr_number && (task.state === 'assigned' || task.state === 'in_progress');
}

/** Respuesta de una lectura empezada antes de un corte: no debe escribir nada. */
export class StaleRead extends Error {
  constructor() {
    super('Lectura de una conexión anterior');
  }
}

/**
 * Cola común de lecturas con `size` plazas para todas las recargas: quien pide una clave que ya
 * está en cola o en marcha recibe la misma promesa, y nunca hay más de `size` a la vez aunque se
 * solapen cargas. Tras `clear` (un corte), lo pendiente de antes se rechaza con `StaleRead`.
 */
export class ReadPool<T> {
  #pending = new Map<string, Promise<T>>();
  #waiting: (() => void)[] = [];
  #active = 0;
  #generation = 0;
  readonly size: number;

  constructor(size: number) {
    this.size = size;
  }

  run(key: string, read: () => Promise<T>): Promise<T> {
    const known = this.#pending.get(key);
    if (known) return known;
    const generation = this.#generation;
    const started = this.#slot()
      .then(async () => {
        try {
          if (generation !== this.#generation) throw new StaleRead();
          const value = await read();
          if (generation !== this.#generation) throw new StaleRead();
          return value;
        } finally {
          this.#release();
        }
      })
      .finally(() => {
        if (this.#pending.get(key) === started) this.#pending.delete(key);
      });
    this.#pending.set(key, started);
    return started;
  }

  /** Tras un corte: nada de antes se reutiliza ni se acepta. */
  clear() {
    this.#generation += 1;
    this.#pending.clear();
  }

  #slot() {
    if (this.#active < this.size) {
      this.#active += 1;
      return Promise.resolve();
    }
    return new Promise<void>((resolve) => this.#waiting.push(resolve));
  }

  #release() {
    const next = this.#waiting.shift();
    if (next) next();
    else this.#active -= 1;
  }
}

/**
 * Contadores del globo de Tareas y del pie. Una tarea sin PR con el informe entregado ya no está
 * abierta: si nadie ha visto su «Resultado», cuenta como resultado por revisar; si ya se vio, no
 * cuenta. El resto de tareas sin cerrar siguen como abiertas.
 */
export function taskCounts(
  tasks: readonly Task[],
  workOf: (taskId: string) => Pick<Dispatch, 'id' | 'state'> | undefined,
  seen: (dispatchId: string) => boolean,
) {
  let open = 0;
  let results: string[] = [];
  for (const task of tasks) {
    if (['merged', 'cancelled', 'failed'].includes(task.state)) continue;
    const work = openWithoutPr(task) ? workOf(task.id) : undefined;
    if (work?.state === 'done') {
      if (!seen(work.id)) results = [...results, task.id];
    } else open += 1;
  }
  return { open, results };
}

/** Conserva todos los últimos informes vigentes; limita solo las marcas de resultados antiguos. */
export function rememberSeenResult(
  seen: readonly string[], dispatchId: string, tasks: readonly Task[],
  workOf: (taskId: string) => Pick<Dispatch, 'id' | 'state'> | undefined,
  tasksReady: boolean,
) {
  if (seen.includes(dispatchId)) return [...seen];
  const all = [...seen, dispatchId];
  if (!tasksReady) return all;
  const current = new Set(tasks.flatMap(task => {
    const work = openWithoutPr(task) ? workOf(task.id) : undefined;
    return work?.state === 'done' ? [work.id] : [];
  }));
  current.add(dispatchId);
  const older = all.filter(id => !current.has(id)).slice(-200);
  const keep = new Set([...older, ...current]);
  return all.filter(id => keep.has(id));
}

/**
 * Columna del tablero. Una tarea sin PR cuyo último intento terminó deja «En curso» y pasa a
 * «Terminada», aunque el daemon no cambie su estado.
 */
export function taskColumn(task: Pick<Task, 'state' | 'pr_number'>, work?: Pick<Dispatch, 'state'>) {
  return openWithoutPr(task) && work?.state === 'done' ? 'done' : taskBoardColumn(task.state);
}

export function taskStatus(
  state: string,
  work?: Pick<Dispatch, 'state'> & { pr?: boolean; seen?: boolean },
  language: Language = 'es',
) {
  function status(key: string, color: string) {
    return {
      key,
      label: translate(`tasks.state.${key}`, language),
      color,
      guidance: translate(`tasks.guidance.${key}`, language),
    };
  }
  if (work && !work.pr && (state === 'assigned' || state === 'in_progress')) {
    if (work.state === 'blocked') return status('blocked', DELIVERED.blocked);
    if (work.state === 'done') {
      const key = work.seen ? 'seen' : 'unseen';
      return status(key, DELIVERED[key]);
    }
  }
  if (!Object.hasOwn(TASK_LABELS, state)) return status('unknown', 'var(--muted)');
  return status(state, TASK_COLORS[state as TaskState]);
}

/** Página de terminadas. La tarea que se sigue (`pinnedId`) se ve aunque quede fuera de la página. */
export function closedTaskPage(tasks: Task[], limit: number, pinnedId?: string | null, workOf?: (id: string) => Pick<Dispatch, 'state'> | undefined, unseen?: ReadonlySet<string>) {
  const closed = tasks.filter((task) => taskColumn(task, workOf?.(task.id)) === 'done');
  return taskPageWithUnseen(closed, limit, pinnedId, unseen);
}

export function taskPageWithUnseen(tasks: Task[], limit: number, pinnedId?: string | null, unseen?: ReadonlySet<string>) {
  const page = taskPage(tasks, limit, pinnedId);
  const ids = new Set(page.items.map(task => task.id));
  for (const task of tasks) {
    if (unseen?.has(task.id) && !ids.has(task.id)) { page.items.push(task); ids.add(task.id); }
  }
  return page;
}

export function taskPage(tasks: Task[], limit: number, pinnedId?: string | null) {
  const items = tasks.slice(0, limit);
  const pinned = pinnedId ? tasks.find((task) => task.id === pinnedId) : undefined;
  if (pinned && !items.includes(pinned)) items.unshift(pinned);
  return { items, total: tasks.length };
}

/** Avanza hasta encontrar tarjetas aún no visibles, incluidas las páginas con ancladas. */
export function nextTaskPage(limit: number, ordered: readonly Task[], visible: readonly Task[]) {
  const ids = new Set(visible.map(task => task.id));
  const index = ordered.findIndex(task => !ids.has(task.id));
  if (index < 0) return { limit, firstAdded: undefined };
  const pages = Math.max(1, Math.ceil((index + 1 - limit) / CLOSED_PAGE));
  return { limit: limit + pages * CLOSED_PAGE, firstAdded: ordered[index].id };
}

/** Un evento recibido mientras se lee la lista no debe perderse al publicar la instantánea. */
export class TaskSnapshots {
  #pending: Map<string, Task> | null = null;
  start() { return this.#pending = new Map<string, Task>(); }
  invalidate() { this.#pending = null; }
  event(task: Task) { this.#pending?.set(task.id, task); }
  finish(ticket: Map<string, Task>, snapshot?: Task[]) {
    if (ticket !== this.#pending) return undefined;
    this.invalidate();
    if (!snapshot) return undefined;
    const tasks = new Map(snapshot.map((task) => [task.id, task]));
    for (const [id, task] of ticket) {
      if ((tasks.get(id)?.updated_at_ms ?? -Infinity) <= task.updated_at_ms) tasks.set(id, task);
    }
    return [...tasks.values()].sort((a, b) => b.updated_at_ms - a.updated_at_ms);
  }
}

export function taskReadiness(task: Pick<Task, 'id' | 'pr_number' | 'head_sha'> | undefined, readiness: MergeReadiness | null) {
  return task?.head_sha && readiness && readiness.task_id === task.id &&
    readiness.pr_number === task.pr_number && readiness.head_sha === task.head_sha ? readiness : null;
}

export function taskCiLabel(task: Task, reply: MergeReadiness | null, language: Language = 'es') {
  const ci = taskReadiness(task, reply)?.ci;
  switch (ci) {
    case 'success': return translate('tasks.checks.success', language);
    case 'pending': return translate('tasks.checks.pending', language);
    case 'failure': return translate('tasks.checks.failure', language);
    case 'no_checks': return translate('tasks.checks.no_checks', language);
    default: return translate('tasks.checks.unknown', language);
  }
}

export class ReadinessRequests {
  #current: symbol | undefined;
  start() { return this.#current = Symbol(); }
  invalidate() { this.#current = undefined; }
  isCurrent(ticket: symbol) { return this.#current === ticket; }
  resolve(ticket: symbol, task: Pick<Task, 'id' | 'pr_number' | 'head_sha'>, reply: MergeReadiness) {
    return this.isCurrent(ticket) ? taskReadiness(task, reply) : null;
  }
}

/**
 * URL web de la forja para un repositorio: la del complemento cuyo repositorio por defecto es
 * ese o, si no, la del primero activo. GitHub sin URL base es github.com; en GitHub Enterprise
 * se quita `/api/v3`. `null` si no hay ninguna.
 */
export function forgeFor(plugins: Plugin[], repo: string | undefined): { web: string; plugin: Plugin } | null {
  if (!repo) return null;
  const active = plugins.filter((p) => p.enabled);
  const plugin = active.find((p) => p.config.default_repo === repo) ?? active[0];
  if (!plugin) return null;
  let base = (plugin.config.base_url ?? '').trim().replace(/\/+$/, '');
  if (plugin.kind === 'github') base = base ? base.replace(/\/api\/v3$/, '') : 'https://github.com';
  if (!/^https?:\/\//.test(base)) return null;
  return { web: base, plugin };
}

/** Enlaces a la issue y al PR de una tarea (los que se puedan formar). */
export function taskLinks(plugins: Plugin[], t: Task): { issue?: string; pr?: string } {
  const f = forgeFor(plugins, t.repo);
  if (!f || !t.repo) return {};
  const repo = `${f.web}/${t.repo}`;
  return {
    issue: t.issue_number ? `${repo}/issues/${t.issue_number}` : undefined,
    pr: t.pr_number ? `${repo}/${f.plugin.kind === 'gitea' ? 'pulls' : 'pull'}/${t.pr_number}` : undefined,
  };
}

/** Tiempo que lleva algo: «menos de 1 min», «23 min», «2 h 5 min», «3 días». */
export function elapsed(since: number, now = Date.now(), language: Language = 'es'): string {
  const min = Math.floor(Math.max(0, now - since) / 60_000);
  if (min < 1) return translate('tasks.where.short', language);
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  if (h < 24) return min % 60 ? `${h} h ${min % 60} min` : `${h} h`;
  const days = Math.floor(h / 24);
  return days === 1 ? translate('tasks.where.day', language) : translate('tasks.where.days', language, { days });
}

/** Qué hace el bot de una tarea, dicho desde ella. `other`: título de la tarea en la que está. */
export function taskBotLine(
  at: TaskBot, name: string, other?: string, now = Date.now(), language: Language = 'es',
): { text: string; tone: 'ok' | 'wait' | 'bad' | '' } {
  const time = at.since_ms ? elapsed(at.since_ms, now, language) : '';
  const since = time ? translate('tasks.where.since', language, { time }) : '';
  const params = { name, since };
  switch (at.place) {
    case 'here': return { text: translate('tasks.where.here', language, params), tone: 'ok' };
    case 'asking': return { text: translate('tasks.where.asking', language, params), tone: 'wait' };
    case 'queued': return { text: translate('tasks.where.queued', language, params), tone: 'wait' };
    case 'elsewhere': {
      const text = other
        ? translate('tasks.where.other', language, { name, other, since: since && language === 'es' ? ',' + since : since })
        : translate('tasks.where.elsewhere', language, params);
      return { text, tone: 'wait' };
    }
    case 'stopped': return { text: translate('tasks.where.stopped', language, params), tone: 'bad' };
    default: return {
      text: time ? translate('tasks.where.idle', language, { name, time }) : translate('tasks.where.new', language, params),
      tone: '',
    };
  }
}

/** Hora (y fecha si no es de hoy) de un instante. */
export function when(ms: number, language: Language = 'es'): string {
  const d = new Date(ms);
  // 24 h con dos dígitos («01:06»), aunque el sistema use otro formato.
  const time = d.toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
  const today = new Date();
  if (d.toDateString() === today.toDateString()) return time;
  return `${d.toLocaleDateString(language === 'en' ? 'en-GB' : 'es-ES', { day: 'numeric', month: 'short' })} ${time}`;
}

/** Duración corta: `850 ms`, `12,4 s`, `3 min`. */
export function duration(ms: number, language: Language = 'es'): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1).replace('.', language === 'en' ? '.' : ',')} s`;
  return `${Math.round(ms / 60_000)} min`;
}
