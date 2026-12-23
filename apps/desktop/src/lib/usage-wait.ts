// Un bot que ha llegado al límite de uso de su IA duerme hasta que se reinicia (#39). Aquí se saca de
// la línea de tiempo cuándo sigue, para decirlo en su chat en vez de «Pensando…» (#1668).
import type { TimelineEntry } from './types';

export interface UsageWait {
  /** Turno que espera. */
  turn: string;
  /** Cuándo sigue solo, en ms. */
  until: number;
  /** Lo que apuntó omabotd, con el error del motor. */
  detail: string;
}

/** La espera que abre (o cierra, `wait: null`) esta entrada; `undefined` si no va de esto. */
export function usageWaitOf(entry: TimelineEntry): { turn: string; wait: UsageWait | null } | undefined {
  if (entry.kind !== 'tool' || entry.tool !== 'engine_usage_limit' || !entry.turn_id) return undefined;
  const turn = entry.turn_id;
  if (entry.result) return { turn, wait: null };
  return { turn, wait: { turn, until: entry.ts_ms + (entry.duration_ms ?? 0), detail: entry.args ?? '' } };
}

/** «23:54», o con el día si no es hoy. */
export function usageWaitTime(until: number, language: 'es' | 'en', now = Date.now()): string {
  const locale = language === 'en' ? 'en-GB' : 'es-ES';
  const date = new Date(until);
  const time = date.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
  if (date.toDateString() === new Date(now).toDateString()) return time;
  return `${time} (${date.toLocaleDateString(locale, { weekday: 'long', day: 'numeric', month: 'long' })})`;
}
