// Indicador de «mantener despierto» (#386, #412): mientras omabotd tiene tomado el inhibidor
// de suspensión, la barra lateral enseña una taza de café con el motivo. La lógica, sin
// interfaz, para probarla con `npm run test:unit`.

import type { AwakeHolder, AwakeKind, KeepAwakeStatus } from './types';

const KIND_LABELS: Record<AwakeKind, string> = {
  turn: 'turno',
  check: 'controles',
  routine: 'rutina',
  routine_soon: 'rutina a punto de vencer',
  terminal: 'sesión en la terminal',
};

/** ¿Se enseña la taza? Solo con el inhibidor tomado de verdad. */
export function showCoffee(status: KeepAwakeStatus | null | undefined): boolean {
  return !!status && status.mode !== 'off' && status.holding;
}

/** «Lumi (turno)», «Pixel (rutina «Parte diario»)», «rutina a punto de vencer». */
export function holderText(h: AwakeHolder, nameOf: (botId: string) => string | undefined): string {
  let what = KIND_LABELS[h.kind] ?? h.kind;
  if (h.detail) what += ` «${h.detail}»`;
  const who = h.bot_id ? nameOf(h.bot_id) : undefined;
  return who ? `${who} (${what})` : what;
}

/**
 * El texto del aviso: qué impide y por qué. Los trabajos iguales se juntan («Lumi (turno) ×2»).
 * Sin trabajo pero aún con el inhibidor tomado, cuánto falta para soltarlo.
 */
export function awakeTooltip(status: KeepAwakeStatus, nameOf: (botId: string) => string | undefined): string {
  const what = status.mode === 'sleep' ? 'no se suspende (cerrar la tapa sí suspende)' : 'no se suspende ni al cerrar la tapa';
  const head = `omaBOT mantiene despierto el equipo: ${what}.`;
  const counts = new Map<string, number>();
  for (const h of status.holders ?? []) {
    const t = holderText(h, nameOf);
    counts.set(t, (counts.get(t) ?? 0) + 1);
  }
  if (counts.size) {
    const list = [...counts].map(([t, n]) => (n > 1 ? `${t} ×${n}` : t));
    return `${head}\nTrabajando: ${list.join(', ')}.`;
  }
  if (status.release_in_ms !== undefined)
    return `${head}\nYa no hay trabajo; lo suelta en ${Math.ceil(status.release_in_ms / 1000)} s.`;
  return head;
}
