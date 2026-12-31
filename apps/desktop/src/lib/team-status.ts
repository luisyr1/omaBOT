// Estado de cada bot en Ajustes y en la guía del equipo (#760): si está disponible, trabajando
// o esperando, y qué puede hacer la persona después. Sin Svelte, para probarlo con node.

import type { BotState, ConnectionInfo, PermissionMode, PermissionModeStatus } from './types';

/** Tono del estado: libre, ocupado, espera a la persona o no se sabe. */
export type AvailabilityTone = 'free' | 'busy' | 'waiting' | 'problem' | 'unknown';

export interface Availability {
  /** Estado en dos o tres palabras: «Disponible», «Trabajando», «Espera tu decisión»… */
  label: string;
  /** Siguiente paso para la persona, en una frase corta. */
  next: string;
  tone: AvailabilityTone;
}

/** Qué está haciendo un bot y qué hacer después. Sin conexión no se afirma nada del bot. */
export function botAvailability(connected: boolean, state: BotState): Availability {
  if (!connected) {
    return { label: 'Estado sin confirmar', next: 'Espera a que vuelva la conexión con omabotd.', tone: 'unknown' };
  }
  switch (state) {
    case 'listening':
    case 'thinking':
    case 'working':
    case 'patrolling':
      return { label: 'Trabajando', next: 'Sigue su avance en Tareas o en su chat.', tone: 'busy' };
    case 'waiting_approval':
      return { label: 'Espera tu decisión', next: 'Respóndele en «Te necesita».', tone: 'waiting' };
    case 'blocked':
      return { label: 'En pausa', next: 'Abre su chat para ver qué le falta.', tone: 'waiting' };
    case 'error':
      return { label: 'Con un error', next: 'Revisa el error en «Te necesita».', tone: 'problem' };
    case 'idle':
    case 'sleeping':
    case 'celebrating':
      return { label: 'Disponible', next: 'Escríbele en su chat para encargarle algo.', tone: 'free' };
  }
}

/** Permisos con los que nace una propuesta: no fija modo propio, así que hereda el global.
 * Una línea sencilla, sin prometer que lo haga todo solo. */
export function inheritedPermissions(globalMode: PermissionMode): string {
  return globalMode === 'auto'
    ? 'Usa los permisos del equipo: hace solo lo que se puede comprobar como seguro y te pregunta lo demás.'
    : 'Usa los permisos del equipo: te pregunta antes de actuar, salvo lo que ya permitan tus reglas.';
}

/** Permisos efectivos de un bot que ya existe: los del equipo o una excepción propia.
 * `undefined`: aún se están leyendo; `null`: no se pudieron leer. */
export function botPermissions(status: PermissionModeStatus | null | undefined): string {
  if (status === undefined) return 'Comprobando sus permisos…';
  if (status === null) return 'Permisos sin confirmar: no se pudieron leer. Revísalos en su ficha.';
  if (status.pause_reason) return `Automático en pausa: ${status.pause_reason}. Ahora te pregunta; puedes reactivarlo en su ficha.`;
  if (!status.override_mode) return inheritedPermissions(status.effective);
  const what = status.effective === 'auto'
    ? 'hace solo lo que se puede comprobar como seguro y te pregunta lo demás'
    : 'te pregunta antes de actuar, salvo lo que ya permitan tus reglas';
  const team = status.global === 'auto' ? 'Automático' : 'Preguntar';
  return `Tiene permisos propios: ${what} (el equipo usa «${team}»).`;
}

/** Estado de la lista del equipo en Ajustes: carga, error, solo el principal o equipo. */
export type TeamListState = 'connecting' | 'offline' | 'loading' | 'alone' | 'team';

export function teamListState(connection: ConnectionInfo['state'], loaded: boolean, bots: number): TeamListState {
  if (connection === 'disconnected') return 'offline';
  if (connection === 'connecting') return loaded ? 'offline' : 'connecting';
  if (!loaded) return 'loading';
  return bots <= 1 ? 'alone' : 'team';
}
