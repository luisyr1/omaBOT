// Chat rápido y enlaces omabot:// (#94), sin interfaz. Pruebas en tests/quick.test.ts.

import type { Bot, Channel, Question, Task } from './types';

/** Clave de `localStorage` con el id del último bot con el que se habló en la app. */
export const LAST_BOT_KEY = 'omabot.rapido.ultimoBot';

/** Lo que manda la app al chat rápido con un enlace `prompt` (nunca se envía solo). */
export interface Prefill {
  text: string;
  bot?: string;
}

/** Enlace `omabot://` para la ventana principal (lo valida el lado Rust). */
export type AppLink =
  | { kind: 'rapido' }
  | { kind: 'abrir' }
  | { kind: 'prompt'; text: string; bot?: string }
  | { kind: 'bot'; id: string }
  | { kind: 'chat'; id: string }
  | { kind: 'tarea'; id: string };

function fold(s: string): string {
  return s
    .normalize('NFD')
    .replace(/\p{Diacritic}/gu, '')
    .toLowerCase();
}

/** Un bot por id, por nombre (sin tildes ni mayúsculas) o por el principio de su id (desde 4). */
export function findBot(bots: Bot[], ref: string | null | undefined): Bot | undefined {
  const r = (ref ?? '').trim();
  if (!r) return undefined;
  const exact = bots.find((b) => b.id === r);
  if (exact) return exact;
  const byName = bots.filter((b) => fold(b.name) === fold(r));
  if (byName.length === 1) return byName[0];
  if (r.length >= 4) {
    const byPrefix = bots.filter((b) => b.id.startsWith(r));
    if (byPrefix.length === 1) return byPrefix[0];
  }
  return undefined;
}

/** Primero el id exacto, luego el nombre exacto de un canal. */
export function findChannel(channels: Channel[], ref: string): Channel | undefined {
  return channels.find((c) => c.id === ref) ?? channels.find((c) => c.name === ref);
}

/** Una tarea por id o por el principio de su id (el id corto de la CLI, desde 4). */
export function findTask(tasks: Task[], ref: string | null | undefined): Task | undefined {
  const r = (ref ?? '').trim();
  if (!r) return undefined;
  const exact = tasks.find((t) => t.id === r);
  if (exact) return exact;
  if (r.length < 4) return undefined;
  const byPrefix = tasks.filter((t) => t.id.startsWith(r));
  return byPrefix.length === 1 ? byPrefix[0] : undefined;
}

/** Con quién se puede hablar en el chat rápido, en orden: el principal (Coordinador) y, si es
 * otro, el último bot con el que se habló en la app. */
export function quickTargets(bots: Bot[], lastBotId: string | null): Bot[] {
  const front = bots.find((b) => b.is_front);
  const last = lastBotId ? bots.find((b) => b.id === lastBotId) : undefined;
  const out: Bot[] = [];
  if (front) out.push(front);
  if (last && last.id !== front?.id) out.push(last);
  if (!out.length && bots[0]) out.push(bots[0]);
  return out;
}

/** Canal donde se habla con un bot: el principal atiende #general; el resto, su directo. */
export function channelFor(bot: Bot | undefined, channels: Channel[]): Channel | undefined {
  if (!bot) return undefined;
  if (bot.is_front) return channels.find((c) => c.name === 'general') ?? channels.find((c) => c.id === bot.channel_id);
  return channels.find((c) => c.id === bot.channel_id);
}

/** Ni Intro en el compositor ni su botón pueden enviar un texto pendiente de confirmación. */
export function messageToSend(draft: string, prefill: Prefill | null, confirmed?: Prefill): string {
  // Un enlace nuevo nunca hereda el clic de la vista previa anterior.
  if (confirmed) return prefill === confirmed ? confirmed.text.trim() : '';
  return prefill ? '' : draft.trim();
}

/** El destino que se muestra antes de confirmar. Un bot solicitado que no existe no se sustituye. */
export function promptTarget(prefill: Prefill, bots: Bot[], channels: Channel[], defaultBot?: Bot) {
  const bot = prefill.bot ? findBot(bots, prefill.bot) : defaultBot;
  return { bot, channel: channelFor(bot, channels) };
}

/** Peticiones de secreto (#340) y preguntas con formulario (#380) pendientes, las más antiguas
 * primero. El chat rápido no las responde: solo avisa y lleva a la app, para que nunca haya dos
 * campos del mismo secreto y los formularios se rellenen con sus valores por defecto a la vista. */
export function pendingSecretAsks(questions: Question[]): Question[] {
  return questions
    .filter((q) => q.state === 'pending' && (!!q.secret || !!q.form))
    .sort((a, b) => a.created_at_ms - b.created_at_ms);
}

/** Pone al día la lista de peticiones de secreto con una pregunta que llega por un evento. */
export function updateSecretAsks(list: Question[], q: Question): Question[] {
  const rest = list.filter((x) => x.id !== q.id);
  return pendingSecretAsks([...rest, q]);
}
