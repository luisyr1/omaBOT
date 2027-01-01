// Modo Autónomo de un bot (#1765): lo que no es pantalla. El puente (`autonomy.rs`) solo acepta ver,
// encender y apagar; la contraseña la pide el sistema y no pasa por aquí.
import { invoke, isWeb } from './transport.ts';

/** Lo que dura encendido como mucho. */
export const HOURS = 8;

export type AutonomyState =
  /** Con `pass` se puede pedir que se encienda mientras nadie lo apague otra vez. */
  | { state: 'off'; pass?: string }
  | { state: 'on'; until_ms: number }
  /** Sigue como estaba; el mensaje es para la persona. */
  | { state: 'refused'; message: string }
  /** Este omaBOT no lo ofrece: no se enseña nada. */
  | { state: 'missing' }
  /** No se ha podido saber cómo está. */
  | { state: 'unknown' };

/** Nunca lanza, y ante la duda no dice que esté apagado. */
async function send(req: Record<string, unknown>): Promise<AutonomyState> {
  if (isWeb()) return { state: 'missing' };
  try {
    const reply = await invoke<AutonomyState>('bot_autonomy', { req });
    return ['on', 'off', 'refused'].includes(reply?.state) ? reply : { state: 'unknown' };
  } catch (reason) {
    return { state: reason === 'unsupported' ? 'missing' : 'unknown' };
  }
}

export const autonomy = {
  get: (botId: string) => send({ type: 'get_autonomy', bot_id: botId }),
  on: (botId: string, pass?: string) => send({ type: 'set_autonomy', bot_id: botId, on: true, pass }),
  off: (botId: string) => send({ type: 'set_autonomy', bot_id: botId, on: false }),
};

/** «hasta las 18:30», y el día si no es hoy. */
export function untilLabel(untilMs: number, now: number, timeZone?: string): string {
  const until = new Date(untilMs);
  const time = new Intl.DateTimeFormat('es', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23', timeZone }).format(until);
  const day = new Intl.DateTimeFormat('en-CA', { timeZone });
  return `hasta las ${time}${day.format(until) === day.format(new Date(now)) ? '' : ' de mañana'}`;
}
