// Parar (#358): el resumen de lo que se paró y el «Esc dos veces». Pruebas en tests/stop.test.ts.

import type { StopSummary } from './types';

/** Plazo entre los dos Esc que paran a un bot ocupado. */
export const DOUBLE_ESC_MS = 1500;

/** ¿Este Esc (en `now`) es el segundo seguido, dentro del plazo, tras el de `armedAt`? */
export function secondEsc(armedAt: number | null, now: number, windowMs = DOUBLE_ESC_MS): boolean {
  return armedAt !== null && now - armedAt >= 0 && now - armedAt <= windowMs;
}

function plural(n: number, one: string, many: string): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** ¿No había nada que parar? (como `StopSummary::is_empty` del daemon). */
export function stopIsEmpty(s: StopSummary): boolean {
  return s.turn_ids.length === 0 && !(s.tasks?.length) && !s.permissions;
}

/** Resumen de los turnos parados. */
function describeTurns(s: StopSummary): string {
  const kept = s.kept ?? 0;
  const keptText = () => `${plural(kept, 'mensaje tuyo', 'mensajes tuyos')} en cola ${kept === 1 ? 'sigue' : 'siguen'}`;
  if (stopIsEmpty(s)) {
    return kept > 0 ? `No había nada en marcha que parar; ${keptText()}.` : 'No había nada en marcha que parar.';
  }
  const parts: string[] = [];
  if (s.cascaded) parts.push(`en cascada, ${plural(s.cascaded, 'turno de otro bot', 'turnos de otros bots')}`);
  if (s.dropped) parts.push(`${plural(s.dropped, 'mensaje encargado descartado', 'mensajes encargados descartados')} en cola`);
  if (s.tasks?.length) parts.push(`${plural(s.tasks.length, 'tarea parada', 'tareas paradas')} (se puede retomar)`);
  if (s.permissions) parts.push(plural(s.permissions, 'petición de permiso cerrada', 'peticiones de permiso cerradas'));
  if (kept > 0) parts.push(keptText());
  return parts.length ? `Parado: ${parts.join('; ')}.` : 'Parado.';
}

/** Resumen para la persona (el mismo texto que `StopSummary::describe` del daemon). */
export function describeStop(s: StopSummary): string {
  const text = describeTurns(s);
  return s.paused ? `${text} Rutinas y rondas en pausa hasta que reanudes (/reanudar u omabot reanudar).` : text;
}
