// Textos y colores del estado de motores y complementos.

import type { EngineEntry, EngineStatus } from './types';

export function engineStatus(s: EngineStatus, personalOnly = false): { text: string; cls: 'ok' | 'warn' | 'bad' | 'off' } {
  switch (s.state) {
    case 'ready':
      return { text: personalOnly ? 'Con sesión personal' : 'Listo', cls: 'ok' };
    case 'not_installed':
      return { text: 'No instalado', cls: 'off' };
    case 'needs_login':
      return { text: personalOnly ? 'Sin sesión personal' : 'Falta iniciar sesión', cls: 'warn' };
    case 'needs_api_key':
      return { text: 'Falta la clave', cls: 'warn' };
    case 'unchecked':
      return { text: 'Sin probar', cls: 'warn' };
    case 'broken':
      return { text: 'No disponible', cls: 'bad' };
  }
}

/** Texto de una opción del selector de motor. */
export function engineOption(e: EngineEntry): string {
  return `${e.display_name} · ${engineStatus(e.status, e.personal_session_only).text.toLowerCase()}`;
}
