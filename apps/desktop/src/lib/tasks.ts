// Tareas: columnas del tablero, nombres y colores de los estados y enlaces a la forja.

import type { Dispatch, MergeReadiness, Plugin, Task, TaskBot, TaskState } from './types';

/** Estado de una tarea en castellano (como `TaskState::label` del daemon). */
export const TASK_LABELS: Record<TaskState, string> = {
  pending: 'pendiente',
  assigned: 'asignada',
  in_progress: 'en curso',
  pr_open: 'PR abierto',
  in_review: 'en revisión',
  changes_requested: 'en corrección',
  awaiting_merge: 'espera tu aprobación',
  stopped: 'parada',
  merged: 'fusionada',
  cancelled: 'cancelada',
  failed: 'fallida',
};

/** Qué ocurre después de cada estado, en lenguaje visible para la primera tarea. */
export const TASK_GUIDANCE: Record<TaskState, string> = {
  pending: 'Espera a que un bot la tome.',
  assigned: 'Está asignada; el bot empezará cuando pueda.',
  in_progress: 'El bot está trabajando; abre Actividad para ver sus avances.',
  pr_open: 'El PR está abierto y espera revisión.',
  in_review: 'El PR está en revisión.',
  changes_requested: 'Un revisor pidió cambios; el bot los corrige antes de seguir.',
  awaiting_merge: 'El PR está listo; te toca decidir si se integra.',
  stopped: 'El turno está parado; puedes retomarlo.',
  merged: 'Los cambios ya están integrados.',
  cancelled: 'La tarea se canceló antes de terminar.',
  failed: 'El intento terminó con error; abre Actividad para ver el motivo.',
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
  { id: 'todo', title: 'Pendiente', states: ['pending', 'assigned'] },
  { id: 'doing', title: 'En curso', states: ['in_progress', 'stopped'] },
  // Solo presentación: tareas sin PR con el informe entregado (ver `taskColumn`); el daemon las
  // sigue teniendo «en curso».
  { id: 'delivered', title: 'Entregadas', states: [] },
  { id: 'review', title: 'En revisión', states: ['pr_open', 'in_review'] },
  { id: 'changes', title: 'En corrección', states: ['changes_requested'] },
  { id: 'merge', title: 'Espera tu aprobación', states: ['awaiting_merge'] },
  { id: 'done', title: 'Terminadas', states: ['merged', 'cancelled', 'failed'], closed: true },
];

export const CLOSED_PAGE = 20;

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

/** Estado del intento en el chat y en el resultado de la tarea. */
export const DISPATCH_LABELS: Record<Dispatch['state'], string> = {
  running: 'En curso', done: 'Terminado', blocked: 'Bloqueado', failed: 'Fallido',
  missing: 'Sin informe', cancelled: 'Cancelado',
};

/**
 * Sin PR, el daemon deja la tarea «en curso» aunque el bot ya haya entregado su informe (`merged`
 * exige un PR): la tarjeta lo dice con el estado del último intento en vez de «trabajando».
 */
const DELIVERED: Partial<Record<Dispatch['state'], { label: string; color: string; guidance: string }>> = {
  done: {
    label: 'informe visto', color: 'var(--green)',
    guidance: 'El bot terminó y ya viste su informe: sigue en «Resultado» y en el chat del principal.',
  },
  blocked: {
    label: 'espera una decisión', color: 'var(--yellow)',
    guidance: 'El bot se paró porque necesita una decisión; el principal te lo pedirá en el chat.',
  },
};

/** Informe entregado que nadie ha abierto todavía: lo que queda es revisarlo. */
const UNSEEN_RESULT = {
  label: 'informe por revisar', color: 'var(--yellow)',
  guidance: 'El bot terminó y dejó su informe: ábrelo en «Resultado» para darlo por visto.',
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

/**
 * Columna del tablero. Una tarea sin PR cuyo último intento terminó deja «En curso» y pasa a
 * «Entregadas», aunque el daemon no cambie su estado.
 */
export function taskColumn(task: Pick<Task, 'state' | 'pr_number'>, work?: Pick<Dispatch, 'state'>) {
  return openWithoutPr(task) && work?.state === 'done' ? 'delivered' : taskBoardColumn(task.state);
}

export function taskStatus(state: string, work?: Pick<Dispatch, 'state'> & { pr?: boolean; seen?: boolean }) {
  const delivered = work && !work.pr && (state === 'assigned' || state === 'in_progress') ? DELIVERED[work.state] : undefined;
  if (delivered && work?.state === 'done' && !work.seen) return UNSEEN_RESULT;
  if (delivered) return delivered;
  if (!Object.hasOwn(TASK_LABELS, state)) {
    return { label: 'Estado desconocido', color: 'var(--muted)', guidance: 'Abre Actividad para consultar el último estado.' };
  }
  const known = state as TaskState;
  return { label: TASK_LABELS[known], color: TASK_COLORS[known], guidance: TASK_GUIDANCE[known] };
}

/** Página de terminadas. La tarea que se sigue (`pinnedId`) se ve aunque quede fuera de la página. */
export function closedTaskPage(tasks: Task[], limit: number, pinnedId?: string | null) {
  const closed = tasks.filter((task) => taskBoardColumn(task.state) === 'done');
  const items = closed.slice(0, limit);
  const pinned = pinnedId ? closed.find((task) => task.id === pinnedId) : undefined;
  if (pinned && !items.includes(pinned)) items.unshift(pinned);
  return { items, total: closed.length };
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

export function taskCiLabel(task: Task, reply: MergeReadiness | null) {
  const readiness = taskReadiness(task, reply);
  if (!readiness) return 'Sin datos';
  return {
    success: 'En verde', pending: 'Pendiente', failure: 'En rojo', no_checks: 'Sin comprobaciones', unknown: 'Sin datos',
  }[readiness.ci] ?? 'Sin datos';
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
export function elapsed(since: number, now = Date.now()): string {
  const min = Math.floor(Math.max(0, now - since) / 60_000);
  if (min < 1) return 'menos de 1 min';
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  if (h < 24) return min % 60 ? `${h} h ${min % 60} min` : `${h} h`;
  const days = Math.floor(h / 24);
  return days === 1 ? '1 día' : `${days} días`;
}

/** Qué hace el bot de una tarea, dicho desde ella. `other`: título de la tarea en la que está. */
export function taskBotLine(at: TaskBot, name: string, other?: string, now = Date.now()): { text: string; tone: 'ok' | 'wait' | 'bad' | '' } {
  const time = at.since_ms ? elapsed(at.since_ms, now) : '';
  const since = time ? ` desde hace ${time}` : '';
  switch (at.place) {
    case 'here': return { text: `${name} trabaja en esta tarea${since}.`, tone: 'ok' };
    case 'asking': return { text: `${name} espera una respuesta${since}.`, tone: 'wait' };
    case 'queued': return { text: `${name} tiene esta tarea en cola.`, tone: 'wait' };
    case 'elsewhere': return { text: other ? `${name} está ahora en otra tarea, «${other}»${since && `,${since}`}.` : `${name} está ahora con otra cosa, fuera de esta tarea${since}.`, tone: 'wait' };
    case 'stopped': return { text: `${name} está parado${since}: terminó su turno sin entregar ni preguntar. Escríbele para que siga.`, tone: 'bad' };
    default: return { text: at.since_ms ? `${name} no trabaja en ella ahora. Su último turno aquí fue hace ${time}.` : `${name} aún no ha empezado.`, tone: '' };
  }
}

/** Hora (y fecha si no es de hoy) de un instante. */
export function when(ms: number): string {
  const d = new Date(ms);
  // 24 h con dos dígitos («01:06»), aunque el sistema use otro formato.
  const time = d.toLocaleTimeString('es-ES', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
  const today = new Date();
  if (d.toDateString() === today.toDateString()) return time;
  return `${d.toLocaleDateString('es-ES', { day: 'numeric', month: 'short' })} ${time}`;
}

/** Duración corta: `850 ms`, `12,4 s`, `3 min`. */
export function duration(ms: number): string {
  if (ms < 1000) return `${ms} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1).replace('.', ',')} s`;
  return `${Math.round(ms / 60_000)} min`;
}
