import type { DaemonEvent, Routine, RoutineSpec } from './types';

export type RoutineSelection = { routine?: Routine; stale?: boolean };
export function expectedRoutineVersion(routine: Routine | undefined, capabilities: readonly string[] | undefined): number | undefined {
  return routine && capabilities?.includes('routine_expected_version') ? routine.updated_at_ms : undefined;
}

export function routineVersionField(expectedUpdatedAtMs: number | undefined): { expected_updated_at_ms: number } | Record<string, never> {
  return expectedUpdatedAtMs === undefined ? {} : { expected_updated_at_ms: expectedUpdatedAtMs };
}

export const updateRoutineRequest = (id: string, routine: RoutineSpec, expectedUpdatedAtMs?: number) => ({
  type: 'update_routine', id, routine, ...routineVersionField(expectedUpdatedAtMs),
});

export const deleteRoutineRequest = (id: string, expectedUpdatedAtMs?: number) => ({
  type: 'delete_routine', id, ...routineVersionField(expectedUpdatedAtMs),
});

export const runRoutineNowRequest = (id: string, expectedUpdatedAtMs?: number) => ({
  type: 'run_routine_now', id, ...routineVersionField(expectedUpdatedAtMs),
});

export function isRoutineVersionConflict(reason: unknown): boolean {
  return String(reason).includes('la rutina ha cambiado desde que la leíste');
}

export function selectRoutine<T extends RoutineSelection>(selection: T, pendingIds: readonly string[]): T | undefined {
  const id = selection.routine?.id;
  return id && pendingIds.includes(id) ? undefined : selection;
}

export function reconcilingRoutineIds(ids: string[], event: DaemonEvent, rows: Routine[] | null): string[] {
  if (event.type === 'routine_changed') {
    const known = rows?.find((row) => row.id === event.routine.id);
    if (known?.updated_at_ms === event.routine.updated_at_ms && known.enabled === event.routine.enabled) return ids;
  }
  const id = event.type === 'routine_changed' ? event.routine.id
    : event.type === 'routine_deleted' ? event.id : undefined;
  return id && !ids.includes(id) ? [...ids, id] : ids;
}

export function invalidateRoutine<T extends RoutineSelection>(selection: T | undefined, event: DaemonEvent): T | undefined {
  if (event.type === 'routine_deleted' && selection?.routine?.id === event.id) {
    return { ...selection, stale: true };
  }
  if (event.type !== 'routine_changed' || !selection?.routine || selection.routine.id !== event.routine.id) return selection;
  const previous = selection.routine;
  return previous.updated_at_ms !== event.routine.updated_at_ms || previous.enabled !== event.routine.enabled
    ? { ...selection, stale: true } : selection;
}

/** Lo que se sabe de la lista: `rows` null es sin leer; `error`, que falló la última lectura. */
export type RoutineList = { rows: Routine[] | null; pendingIds: readonly string[]; error: string };
export type RoutineState = 'current' | 'loading' | 'failed' | 'changed' | 'deleted';

/** Estado de la rutina abierta en el editor o en la confirmación. Solo `current` permite actuar. */
export function routineState(selection: RoutineSelection, { rows, pendingIds, error }: RoutineList): RoutineState {
  const previous = selection.routine;
  if (!previous) return 'current';
  if (!rows || pendingIds.includes(previous.id)) return error ? 'failed' : 'loading';
  const row = rows.find((item) => item.id === previous.id);
  if (!row) return 'deleted';
  return selection.stale || row.updated_at_ms !== previous.updated_at_ms || row.enabled !== previous.enabled
    ? 'changed' : 'current';
}

export function isCurrentRoutine(
  selection: RoutineSelection | undefined,
  rows: Routine[] | null,
  pendingIds: readonly string[] = [],
): boolean {
  return !!selection && routineState(selection, { rows, pendingIds, error: '' }) === 'current';
}

export type RoutineNotice = { role: 'alert' | 'status'; text: string; action?: string };

/** Por qué no se puede actuar sobre la rutina abierta; nada si está al día. */
export function selectionNotice(state: RoutineState, retry: string): RoutineNotice | undefined {
  switch (state) {
    case 'current': return;
    case 'loading': return { role: 'status', text: 'Esperando la versión actual de la rutina…' };
    case 'failed': return { role: 'alert', text: 'No se pudo comprobar la versión actual de la rutina. Pulsa «Reintentar» para volver a leerla.' };
    case 'changed': return { role: 'alert', text: `La rutina cambió. Cancela y ${retry}.` };
    case 'deleted': return { role: 'alert', text: 'La rutina ya no existe. Cancela para volver a la lista.' };
  }
}

/** Aviso general de la lista. Va fuera de la lista, el editor y la confirmación: se ve en los tres. */
export function listNotice({ rows, pendingIds, error }: RoutineList, connected: boolean): RoutineNotice | undefined {
  if (!connected) return;
  if (error) return { role: 'alert', text: error, action: 'Reintentar' };
  if (pendingIds.length) {
    return { role: 'status', action: 'Consultar de nuevo',
      text: `Actualizando ${pendingIds.length === 1 ? 'una rutina' : `${pendingIds.length} rutinas`}…` };
  }
  if (!rows) return { role: 'status', text: 'Cargando rutinas…' };
}

export type Schedule = {
  mode: 'daily' | 'workdays' | 'weekly' | 'hours' | 'advanced' | 'keep';
  time: string;
  weekday: number;
  hours: number;
  cron: string;
  zone: string;
};

const days = ['domingo', 'lunes', 'martes', 'miércoles', 'jueves', 'viernes', 'sábado'];
const two = (n: string | number) => String(n).padStart(2, '0');
export const routineDate = (ms: number) => new Date(ms).toLocaleString('es-ES', { dateStyle: 'medium', timeStyle: 'short' });

export function readSchedule(routine?: Routine): Schedule {
  const trigger = routine?.trigger;
  const initial: Schedule = { mode: routine ? 'keep' : 'daily', time: '09:00', weekday: 1, hours: 2, cron: '', zone: '' };
  if (trigger?.kind !== 'cron') return initial;
  const { expr, tz } = trigger;
  const cron = expr.trim();
  const base = { ...initial, cron: expr, zone: tz ?? '' };
  if (!tz && cron === '0 * * * *') return { ...base, mode: 'hours', hours: 1 };
  const step = /^0 \*\/(\d{1,2}) \* \* \*$/.exec(cron);
  if (!tz && step && [2, 3, 4, 6, 8, 12].includes(Number(step[1]))) {
    return { ...base, mode: 'hours', hours: Number(step[1]) };
  }
  const simple = /^(\d{1,2}) (\d{1,2}) \* \* (\*|1-5|[0-6])$/.exec(cron);
  if (!tz && simple && Number(simple[1]) < 60 && Number(simple[2]) < 24) {
    const weekday = simple[3];
    return { ...base, time: `${two(simple[2])}:${two(simple[1])}`,
      mode: weekday === '*' ? 'daily' : weekday === '1-5' ? 'workdays' : 'weekly',
      weekday: weekday.length === 1 && weekday !== '*' ? Number(weekday) : 1 };
  }
  return { ...base, mode: 'advanced' };
}

export function triggerFor(schedule: Schedule, previous?: Routine['trigger']): Routine['trigger'] {
  const { mode, time, weekday, hours, cron, zone } = schedule;
  if (mode === 'keep' && previous) return previous;
  if (mode === 'advanced') return { kind: 'cron', expr: cron.trim(), tz: zone.trim() || undefined };
  if (mode === 'hours') return { kind: 'cron', expr: hours === 1 ? '0 * * * *' : `0 */${hours} * * *` };
  const [hour, minute] = time.split(':').map(Number);
  return { kind: 'cron', expr: `${minute} ${hour} * * ${mode === 'workdays' ? '1-5' : mode === 'weekly' ? weekday : '*'}` };
}

export function describeSchedule(routine: Routine): string {
  const trigger = routine.trigger;
  if (trigger.kind === 'once') return `${trigger.on ? 'Al recibir un evento o al vencer el plazo' : 'Una vez'} · ${routineDate(trigger.at_ms)}`;
  if (trigger.kind === 'event') return 'Al recibir un evento';
  const { mode, time, weekday, hours } = readSchedule(routine);
  switch (mode) {
    case 'daily': return `Cada día a las ${time}`;
    case 'workdays': return `De lunes a viernes a las ${time}`;
    case 'weekly': return `Cada ${days[weekday]} a las ${time}`;
    case 'hours': return hours === 1 ? 'Cada hora' : `Cada ${hours} horas`;
    default: return plainCron(trigger.expr, trigger.tz) ?? `Cron · ${trigger.expr} · ${trigger.tz ?? 'hora del sistema'}`;
  }
}

const listed = (items: string[]) => items.length < 2 ? items.join() : `${items.slice(0, -1).join(', ')} y ${items.at(-1)}`;

/** Un cron de horas y días sueltos, dicho como se diría en voz alta; nada si no es de esos. */
export function plainCron(expr: string, tz?: string): string | undefined {
  const [minute, hour, day, month, weekday, ...rest] = expr.trim().split(/\s+/);
  if (!weekday || rest.length || month !== '*') return;
  const zone = tz ? ` (hora de ${tz.split('/').at(-1)!.replaceAll('_', ' ')})` : '';
  const every = /^\*\/(\d{1,2})$/.exec(minute);
  if (every && hour === '*' && day === '*' && weekday === '*' && Number(every[1]) > 1 && 60 % Number(every[1]) === 0) return `Cada ${Number(every[1])} minutos`;
  if (!/^\d{1,2}$/.test(minute) || Number(minute) > 59) return;
  let when: string;
  const step = /^\*\/(\d{1,2})$/.exec(hour);
  if (hour === '*') when = Number(minute) ? `cada hora, a los ${Number(minute)} minutos` : 'cada hora';
  else if (step && Number(step[1]) > 1 && 24 % Number(step[1]) === 0) when = `cada ${Number(step[1])} horas${Number(minute) ? `, a los ${Number(minute)} minutos` : ''}`;
  else if (/^\d{1,2}(,\d{1,2})*$/.test(hour) && hour.split(',').every((h) => Number(h) < 24)) when = `a las ${listed(hour.split(',').map((h) => `${two(h)}:${two(minute)}`))}`;
  else return;
  let which: string;
  if (day !== '*') {
    if (weekday !== '*' || !/^\d{1,2}$/.test(day) || Number(day) < 1 || Number(day) > 31) return;
    which = `El día ${Number(day)} de cada mes`;
  } else if (weekday === '*') which = when.startsWith('a las') ? 'Cada día' : '';
  else if (weekday === '1-5') which = 'De lunes a viernes';
  else if (/^[0-7](,[0-7])*$/.test(weekday)) which = `Cada ${listed(weekday.split(',').map((d) => days[Number(d) % 7]))}`;
  else return;
  const text = which ? `${which}${when.startsWith('a las') ? ' ' : ', '}${when}` : when[0].toUpperCase() + when.slice(1);
  return text + zone;
}

/** «Hoy a las 18:00», «Mañana a las 9:30», «El lunes a las 9:00» o la fecha si queda lejos. */
export function nextRunText(ms: number, now: number): string {
  const date = new Date(ms);
  const midnight = (at: number) => new Date(at).setHours(0, 0, 0, 0);
  const ahead = Math.round((midnight(ms) - midnight(now)) / 86_400_000);
  const time = `a las ${two(date.getHours())}:${two(date.getMinutes())}`;
  if (ahead === 0) return `Hoy ${time}`;
  if (ahead === 1) return `Mañana ${time}`;
  if (ahead > 1 && ahead < 7) return `El ${days[date.getDay()]} ${time}`;
  return `El ${date.toLocaleDateString('es-ES', { day: 'numeric', month: 'long' })} ${time}`;
}

/** Orientativa, solo para los horarios sencillos. No sustituye a next_run_ms. */
export function previewNext(schedule: Schedule, now: number): number | undefined {
  const { mode, time, weekday, hours } = schedule;
  if (mode === 'advanced' || mode === 'keep') return;
  const [hour, minute] = time.split(':').map(Number);
  const start = Math.floor(now / 60_000) * 60_000;
  for (let offset = 1; offset <= 8 * 1440; offset++) {
    const date = new Date(start + offset * 60_000);
    if (mode === 'hours') {
      if (!date.getMinutes() && date.getHours() % hours === 0) return +date;
      continue;
    }
    if (date.getHours() !== hour || date.getMinutes() !== minute) continue;
    if (mode === 'weekly' && date.getDay() !== weekday) continue;
    if (mode === 'workdays' && (date.getDay() === 0 || date.getDay() === 6)) continue;
    return +date;
  }
}

export function routineSpec(previous: Routine | undefined, fields: Pick<RoutineSpec, 'bot_id' | 'name' | 'instruction' | 'trigger'>): RoutineSpec {
  return {
    ...fields,
    enabled: previous?.enabled ?? true,
    catch_up: previous?.catch_up ?? true,
    precheck: previous?.precheck,
    session: previous?.session,
    until_ms: previous?.until_ms,
    max_runs: previous?.max_runs,
    engine: previous?.engine,
    model: previous?.model,
    tools: previous?.tools,
  };
}

const statuses: Record<string, string> = {
  running: 'En marcha', ok: 'Completada', silent: 'Sin novedades', failed: 'Falló',
  cancelled: 'Cancelada', interrupted: 'Interrumpida', skipped_precheck: 'Omitida por la precomprobación',
  skipped_unchanged: 'Omitida: sin cambios', skipped_overlap: 'Omitida: ya había una en marcha',
  skipped_missed: 'Omitida: pasó su hora', skipped_limit: 'Omitida: alcanzó un límite',
  skipped_unapproved: 'Omitida: definición sin aprobar',
};
export const routineStatus = (status?: string) => status ? statuses[status] ?? 'Resultado desconocido' : 'Sin ejecuciones';
