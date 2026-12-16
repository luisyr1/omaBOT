import type { BotState, DaemonEvent } from './types';

const STATE_NOW: Record<BotState, string> = {
  idle: 'En reposo',
  listening: 'Preparando el turno',
  thinking: 'Pensando',
  working: 'Trabajando',
  waiting_approval: 'Espera tu decisión',
  blocked: 'En pausa',
  error: 'El turno falló',
  celebrating: 'Celebrando',
  sleeping: 'Descansando',
  patrolling: 'De ronda',
};

function toolActivity(tool: string) {
  switch (tool) {
    case 'Read':
    case 'Glob':
    case 'Grep':
      return 'Consultando archivos';
    case 'Edit':
    case 'Write':
    case 'MultiEdit':
    case 'file_change':
      return 'Editando archivos';
    case 'Bash':
    case 'command_execution':
      return 'Ejecutando una orden';
    case 'WebSearch':
    case 'web_search':
      return 'Buscando en la web';
    case 'WebFetch':
      return 'Consultando una página';
    case 'engine_quiet':
    case 'engine_stalled':
      return 'Esperando al motor';
    case 'engine_fallback':
      return 'Cambiando de motor';
    default:
      return 'Trabajando';
  }
}

/** Proyección redactada por construcción: solo frases fijas, nunca argumentos, rutas,
 * nombres de herramientas desconocidas, texto de planes, notas, errores ni mensajes. */
export function petActivity(event: DaemonEvent): { id: string; text?: string } | undefined {
  switch (event.type) {
    case 'tool_activity':
      return { id: event.bot_id, text: toolActivity(event.tool) };
    case 'turn_plan':
      return event.steps.some((step) => step.status === 'in_progress')
        ? { id: event.bot_id, text: 'Avanzando en el plan' }
        : { id: event.bot_id };
    case 'message_delta':
      return { id: event.bot_id, text: 'Escribiendo una respuesta' };
    case 'message_done':
    case 'turn_cancelled':
    case 'bot_state_changed':
    case 'bot_deleted':
      return { id: event.bot_id };
  }
}

export function nowLine(connected: boolean, state: BotState, activity?: string): string {
  if (!connected) return 'Sin conexión';
  if (activity && (state === 'working' || state === 'thinking' || state === 'patrolling')) return activity;
  return STATE_NOW[state];
}

/** Contorno para el acento decorativo. El negro o blanco con más contraste frente al
 * relleno alcanza al menos 4,58:1, incluso si el relleno coincide con la superficie. */
export function accentOutline(color: string): '#000' | '#fff' {
  if (!/^#[0-9a-f]{6}$/i.test(color)) return '#000';
  const luminance = [0.2126, 0.7152, 0.0722].reduce((sum, weight, i) => {
    const s = parseInt(color.slice(1 + i * 2, 3 + i * 2), 16) / 255;
    return sum + weight * (s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4);
  }, 0);
  return luminance + 0.05 >= Math.sqrt(0.05 * 1.05) ? '#000' : '#fff';
}
