// «Tomar el control» del navegador de un bot (#207, #1607). El daemon lleva el recorrido en
// tarjetas sueltas; aquí se ven como una sola que cambia de fase.
import type { Question } from './types';

export const HANDOFF_ACTION = 'browser_handoff_control';
export const TAKE = 'Tomar el control';
export const AGAIN = 'Abrir otra vez';
export const RETURN = 'Listo, sigue tú';
export const MORE = 'Necesito más tiempo';
export const LATER = 'Ahora no';
export const UNABLE = 'No he podido';

/**
 * `asking`: aún no hay ventana. `opening`: abriéndose. `control`: la persona la tiene.
 * `closing`: se acabó el plazo y se está cerrando. `retry`: se puede volver a abrir. `over`: nadie
 * respondió y el bot siguió sin ello.
 */
export type HandoffPhase = 'asking' | 'opening' | 'control' | 'closing' | 'retry' | 'over';

/** Lo que solo sabe esta ventana de la app: qué se pulsó mientras llega la tarjeta siguiente. */
export interface HandoffQuestion extends Question {
  handoff_answer?: string;
  /** Se agotó el tiempo y el bot siguió sin ofrecer otra ventana. */
  handoff_over?: boolean;
}

export function isHandoff(q: Pick<Question, 'approval'> | undefined): boolean {
  return q?.approval?.action === HANDOFF_ACTION;
}

/** ¿Sigue la cesión tras este botón? Entonces llega otra tarjeta y esta no se da por resuelta. */
export function handoffGoesOn(answer: string | undefined): boolean {
  return answer === TAKE || answer === AGAIN || answer === MORE;
}

/** Un omabotd anterior manda «Devolver» y «Cancelar»: lo que no es pedir es tener el control. */
export function handoffPhase(q: HandoffQuestion): HandoffPhase {
  const options = q.options ?? [];
  const control = !options.includes(TAKE) && !options.includes(AGAIN);
  if (q.state === 'expired') return control && !q.handoff_over ? 'closing' : 'over';
  if (q.handoff_answer) return q.handoff_answer === MORE ? 'control' : 'opening';
  return control ? 'control' : options.includes(AGAIN) ? 'retry' : 'asking';
}

/** Dominio de la cesión, del alcance que ha comprobado omabotd (nunca del texto). */
export function handoffSite(q: Pick<Question, 'approval'>): string {
  try {
    return new URL(q.approval?.scope ?? '').host;
  } catch {
    return '';
  }
}

export interface HandoffText {
  before: string;
  /** El dominio, para destacarlo; vacío si el texto no lo trae. */
  site: string;
  after: string;
  /** «Mientras, Atlas no ve ni toca nada.», aparte. */
  privacy: string;
}

/** ¿Se resolvió antes de su hora? Entonces no caducó: se cerró la ventana o se paró el turno. */
export function handoffCutShort(q: Pick<Question, 'expires_at_ms' | 'answered_at_ms'>): boolean {
  return (q.answered_at_ms ?? Date.now()) < (q.expires_at_ms ?? 0);
}

const PRIVACY = '. Mientras, ';

/**
 * Trozos de la frase del daemon. Solo destaca el primer dominio: va antes de lo que cita del bot.
 * La coletilla de privacidad solo existe con el control en la mano, cuya frase no cita al bot.
 */
export function handoffText(q: HandoffQuestion): HandoffText {
  const cut = handoffPhase(q) === 'control' ? q.question.lastIndexOf(PRIVACY) : -1;
  const main = cut < 0 ? q.question : q.question.slice(0, cut + 1);
  const privacy = cut < 0 ? '' : q.question.slice(cut + 2);
  const site = handoffSite(q);
  const at = site ? main.indexOf(site) : -1;
  if (at < 0) return { before: main, site: '', after: '', privacy };
  return { before: main.slice(0, at), site, after: main.slice(at + site.length), privacy };
}

/** Avisa de que se acaba con tiempo de pedir más. */
export const HANDOFF_SOON_MS = 120_000;

export function handoffTimeLeft(expiry: number, now: number): string {
  const left = Math.max(0, expiry - now);
  if (left < 60_000) return 'queda menos de 1 minuto';
  const minutes = Math.round(left / 60_000);
  return minutes === 1 ? 'queda 1 minuto' : `quedan ${minutes} minutos`;
}

/** Una sola tarjeta de cesión por bot: la última. Las demás preguntas, tal cual. */
export function oneHandoffPerBot<T extends Question>(questions: T[]): T[] {
  const last = new Map<string, T>();
  for (const q of questions) if (isHandoff(q)) last.set(q.bot_id, q);
  return questions.filter((q) => !isHandoff(q) || last.get(q.bot_id) === q);
}

/** Cómo queda contada en el chat. */
export function handoffSettled(q: Pick<Question, 'approval'>, given: string | undefined): { what: string; result: string; tone: 'yes' | 'no' | 'done'; cheer?: boolean } {
  const what = handoffSite(q);
  if (given === RETURN) return { what, result: 'Le has devuelto el navegador', tone: 'yes', cheer: true };
  if (given === LATER) return { what, result: 'Lo has dejado para otro momento', tone: 'no' };
  if (given === UNABLE) return { what, result: 'No has podido y ya lo sabe', tone: 'no' };
  return { what, result: 'Navegador devuelto', tone: 'done' };
}

/** Lo que se le dice al bot cuando la persona vuelve tarde. */
export function handoffResume(site: string): string {
  return `Ya puedo. Vuelve a pasarme el navegador${site ? ` para ${site}` : ''} y sigue por donde ibas.`;
}
