/**
 * «Reintentar» un turno que terminó sin respuesta (#360) desde el chat: una sola vez por aviso
 * y anunciado a quien usa lector de pantalla. Sin estado propio: `store.svelte.ts` guarda el
 * registro (reactivo) y la vista decide con estas funciones.
 */

/** `sending`: el reintento va hacia omabotd; `done`: lo aceptó y corre un turno nuevo. */
export type TurnRetry = 'sending' | 'done';

/**
 * Pide el reintento del aviso `id` si no hay otro en vuelo ni aceptado para el mismo aviso:
 * Intro dos veces seguidas no lanza dos turnos. Si la petición falla, se puede volver a pedir.
 * Devuelve la respuesta de `send` o `null` si no ha pedido nada.
 */
export async function requestTurnRetry<T>(
  retries: Record<string, TurnRetry>,
  id: string,
  send: (id: string) => Promise<T>,
): Promise<T | null> {
  if (retries[id]) return null;
  retries[id] = 'sending';
  try {
    const reply = await send(id);
    retries[id] = 'done';
    return reply;
  } catch (error) {
    delete retries[id];
    throw error;
  }
}

/**
 * Se ofrece «Reintentar» mientras el aviso sea reintentable y nadie lo haya reintentado ya desde
 * esta ventana: si el turno nuevo vuelve a fallar, omabotd deja otro aviso con su propio botón.
 */
export function retryOffered(retryable: boolean | undefined, state: TurnRetry | undefined): boolean {
  return !!retryable && state !== 'done';
}

/** Lo que se anuncia del aviso «El turno de X terminó sin respuesta: …», con qué hacer. */
export function turnFailureAnnouncement(text: string): string {
  const head = text.trim().split('\n')[0].trim();
  return `${/[.!?…]$/.test(head) ? head : `${head}.`} Pulsa «Reintentar» para volver a intentarlo.`;
}

/**
 * Tras releer el historial de un chat ya cargado (al reconectar), el último aviso reintentable que
 * la ventana no tenía: el turno falló durante el corte y ningún evento lo contó. En la primera
 * carga (`before` vacío) no hay nada nuevo que anunciar.
 */
export function newTurnFailure<T extends { id: string; retryable?: boolean }>(
  merged: readonly T[],
  before: ReadonlySet<string>,
): T | undefined {
  if (!before.size) return undefined;
  for (let i = merged.length - 1; i >= 0; i--) {
    const m = merged[i];
    if (m.retryable && !before.has(m.id)) return m;
  }
  return undefined;
}
