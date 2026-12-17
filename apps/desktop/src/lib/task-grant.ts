import type { TaskGrantOffer } from './types';

export const supportsTaskGrants = (capabilities: string[] | undefined): boolean =>
  capabilities?.includes('task_grants') ?? false;

/** Máximo documentado en docs/nucleo.md; coincide con TASK_GRANT_TTL del daemon. */
export const TASK_GRANT_MAX_HOURS = 8;

export function taskGrantExpiryNotice(): string {
  return `Caduca sola, como máximo ${TASK_GRANT_MAX_HOURS} horas después de permitirlo. También acaba si la tarea se cierra, se detiene, falla o cambia de bot, si cambia la carpeta de trabajo verificada o si se reinicia omaBOT.`;
}

export function taskGrantOfferAvailable(offer: TaskGrantOffer | null): offer is TaskGrantOffer {
  // La vigencia la decide el daemon; expires_at_ms no es una caducidad local.
  return offer !== null;
}

export const taskGrantActionDisabled = (connected: boolean, busy: boolean): boolean => !connected || busy;

export function finishTaskGrantBusyToken(
  currentBusyToken: number | null,
  finishedToken: number,
): number | null {
  return currentBusyToken === finishedToken ? null : currentBusyToken;
}

const YES = /^(s[ií]|permitir|aprobar|aprob[oó]|vale|ok|adelante|yes|allow|approve)(?=$|[\s,.!:;])/i;
const NO = /^(no|denegar|rechazar|deny|cancelar)(?=$|[\s,.!:;])/i;

export function taskGrantAnswer(options: string[] | undefined, safe?: string): string | null {
  const candidates = (options ?? []).filter((option) => option !== safe && !NO.test(option));
  return candidates.find((option) => YES.test(option)) ?? candidates[0] ?? null;
}

/** Liga cada respuesta de oferta a la pregunta que la pidió, incluso al cambiar de tarjeta. */
export class TaskGrantOfferRequests {
  #generation = 0;
  #questionId: string | null = null;

  start(questionId: string): number {
    this.#questionId = questionId;
    return ++this.#generation;
  }

  invalidate(): void {
    this.#questionId = null;
    this.#generation++;
  }

  isCurrent(token: number, questionId: string): boolean {
    return token === this.#generation && questionId === this.#questionId;
  }

  resolve(token: number, questionId: string, offer: TaskGrantOffer | null): TaskGrantOffer | null {
    return token === this.#generation && questionId === this.#questionId ? offer : null;
  }
}

/** La oferta que se revalida debe seguir siendo para la misma tarea, acción y alcance. */
export function taskGrantOfferMatches(
  shown: TaskGrantOffer,
  current: TaskGrantOffer | null,
): current is TaskGrantOffer {
  // expires_at_ms es el vencimiento previsto de la concesión si se acepta ahora,
  // no el vencimiento de la oferta; la oferta se valida por pregunta y turno.
  return !!current &&
    shown.task_id === current.task_id &&
    shown.approval.action === current.approval.action &&
    shown.approval.scope === current.approval.scope;
}

export function taskGrantClickContextMatches(
  expected: { questionId: string; channelId: string | null; connection: object },
  current: { questionId: string; channelId: string | null; connection: object; questionPending: boolean },
): boolean {
  return expected.questionId === current.questionId && expected.channelId === current.channelId &&
    expected.connection === current.connection && current.questionPending;
}

export async function answerTaskGrantAfterRevalidation(options: {
  revalidate: () => Promise<TaskGrantOffer | null>;
  matches: (current: TaskGrantOffer | null) => boolean;
  isCurrent: () => boolean;
  answer: () => Promise<unknown>;
}): Promise<'stale' | 'unavailable' | 'answered'> {
  const current = await options.revalidate();
  if (!options.isCurrent()) return 'stale';
  if (!options.matches(current)) return 'unavailable';
  if (!options.isCurrent()) return 'stale';
  await options.answer();
  return 'answered';
}
