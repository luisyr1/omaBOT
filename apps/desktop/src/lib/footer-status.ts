// Línea de estado del pie de la barra lateral (#522): una sola frase con lo más importante
// ahora mismo y adónde ir al pulsarla. Sin dependencias de Svelte, para probarla con node.

import type { BotState, ConnectionInfo } from './types';

/** Adónde lleva la línea al pulsarla (`null`: no es pulsable). */
export type FooterTarget = 'inbox' | 'tasks' | 'settings' | 'gateways' | 'system' | null;

/** Color del punto: rojo (`bad`), amarillo (`warn`, `wait`), azul (`busy`) o verde (`ok`). */
export type FooterTone = 'bad' | 'warn' | 'wait' | 'busy' | 'ok';

export interface FooterStatus {
  text: string;
  tone: FooterTone;
  target: FooterTarget;
  /** Tooltip: todo lo que aplica, de más a menos importante, y la versión y el motor. */
  title: string;
}

export interface FooterInput {
  connection: ConnectionInfo;
  /** Versión del daemon y motor por defecto (`status`): solo van en el tooltip. */
  daemonVersion?: string;
  defaultEngine?: string;
  /** Tipos de los elementos de «Te necesita», en su orden. */
  attention: readonly string[];
  /** Pasarelas activadas con su estado. */
  gateways: readonly { kind: string; enabled: boolean; state: string }[];
  /** Ya ha llegado la foto de las pasarelas de esta conexión: sin ella no se anuncia calma. */
  gatewaysKnown: boolean;
  /** Estado de cada bot del equipo y del principal. */
  states: readonly BotState[];
  /** Tareas sin cerrar (sin contar las que ya entregaron su resultado). */
  openTasks: number;
  /** Tareas terminadas sin PR cuyo «Resultado» aún no se ha visto en Tareas. */
  resultsToReview?: number;
}

const GATEWAY_NAMES: Record<string, string> = { telegram: 'Telegram', slack: 'Slack', discord: 'Discord' };
/** Estados que cuentan como «trabajando». */
const BUSY: readonly BotState[] = ['thinking', 'working'];
/** Avisos que ya tienen su propia línea; el resto de la bandeja va a «te necesitan». */
const OWN_LINE = new Set(['signed_out', 'disk_low', 'gateway_delivery', 'bot_error', 'task_failed', 'question', 'approval']);

function plural(n: number, one: string, many: string): string {
  return `${n} ${n === 1 ? one : many}`;
}

interface Line {
  text: string;
  tone: FooterTone;
  target: FooterTarget;
}

/** Todo lo que aplica, por prioridad: lo que impide trabajar, lo que espera a la persona,
 * lo que está en marcha y, si no hay nada, la calma. */
function lines(i: FooterInput): Line[] {
  const out: Line[] = [];
  const count = (kind: string) => i.attention.filter((k) => k === kind).length;

  // 1. Lo que impide trabajar: motor sin sesión, pasarela caída, disco lleno.
  const signedOut = count('signed_out');
  if (signedOut) {
    out.push({ text: signedOut === 1 ? 'Motor sin sesión' : `${signedOut} motores sin sesión`, tone: 'bad', target: 'inbox' });
  }
  const down = i.gateways.filter((g) => g.enabled && g.state === 'error');
  if (down.length) {
    const name = down.length === 1 ? `Pasarela ${GATEWAY_NAMES[down[0].kind] ?? down[0].kind}` : `${down.length} pasarelas`;
    out.push({ text: `${name} ${down.length === 1 ? 'desconectada' : 'desconectadas'}`, tone: 'bad', target: 'gateways' });
  } else if (count('gateway_delivery')) {
    out.push({ text: 'Pasarela sin entregar', tone: 'bad', target: 'inbox' });
  }
  if (count('disk_low')) out.push({ text: 'Poco espacio en disco', tone: 'bad', target: 'system' });

  // 2. Errores por revisar.
  const errors = count('bot_error') + count('task_failed');
  if (errors) out.push({ text: plural(errors, 'error por revisar', 'errores por revisar'), tone: 'bad', target: 'inbox' });

  // 3. Lo que espera respuesta de la persona.
  const questions = count('question');
  const approvals = count('approval');
  if (questions && approvals) {
    out.push({ text: `${questions + approvals} esperan tu respuesta`, tone: 'warn', target: 'inbox' });
  } else if (questions) {
    out.push({ text: plural(questions, 'pregunta pendiente', 'preguntas pendientes'), tone: 'warn', target: 'inbox' });
  } else if (approvals) {
    out.push({ text: plural(approvals, 'aprobación pendiente', 'aprobaciones pendientes'), tone: 'warn', target: 'inbox' });
  }
  const rest = i.attention.filter((k) => !OWN_LINE.has(k)).length;
  if (rest) out.push({ text: `${rest} ${rest === 1 ? 'cosa te necesita' : 'cosas te necesitan'}`, tone: 'warn', target: 'inbox' });

  // 4. Trabajo en curso.
  const busy = i.states.filter((s) => BUSY.includes(s)).length;
  if (busy) out.push({ text: plural(busy, 'bot trabajando', 'bots trabajando'), tone: 'busy', target: 'tasks' });
  return out;
}

/** La línea del pie según el estado real. Si aplican varias cosas, manda la primera de
 * `lines` (tono y destino), se nombra también la segunda y el resto se cuenta como «N más»
 * (el detalle, en el tooltip). */
export function footerStatus(i: FooterInput): FooterStatus {
  const about = [
    i.daemonVersion ? `omabotd ${i.daemonVersion}` : 'omabotd',
    i.defaultEngine ? `motor por defecto: ${i.defaultEngine}` : '',
  ]
    .filter(Boolean)
    .join(' · ');

  if (i.connection.state === 'connecting') {
    return { text: 'Conectando con omabotd…', tone: 'wait', target: null, title: i.connection.socket };
  }
  if (i.connection.state === 'disconnected') {
    const secs = Math.round((i.connection.retry_in_ms ?? 0) / 100) / 10;
    const title = [
      'No se puede conectar con omaBOT. Comprueba que la aplicación esté abierta; se volverá a intentar automáticamente.',
      i.connection.error,
      i.connection.socket,
    ].filter(Boolean).join('\n');
    return { text: `Sin conexión · reintento en ${secs} s`, tone: 'bad', target: null, title };
  }

  const all = lines(i);
  const unknown = i.gatewaysKnown ? [] : ['Pasarelas: sin confirmar'];
  if (!all.length) {
    const calm = i.gatewaysKnown ? 'Conectado · todo en calma' : 'Conectado';
    const results = i.resultsToReview ?? 0;
    const work = [
      results ? plural(results, 'resultado por revisar', 'resultados por revisar') : '',
      i.openTasks ? plural(i.openTasks, 'tarea abierta', 'tareas abiertas') : '',
    ].filter(Boolean);
    const text = work.length ? `Conectado · ${work.join(' · ')}` : calm;
    return { text, tone: 'ok', target: work.length ? 'tasks' : 'settings', title: [...unknown, about].join('\n') };
  }
  // Las dos primeras se dicen con su nombre y cantidad; si hay más, cuántas («N más»), con el
  // detalle en el tooltip. Un «+N» suelto no decía qué era.
  const [first, second, ...others] = all;
  return {
    text: [first.text, second?.text, others.length ? `${others.length} más` : ''].filter(Boolean).join(' · '),
    tone: first.tone,
    target: first.target,
    title: [...all.map((l) => l.text), ...unknown, about].join('\n'),
  };
}

/** Texto accesible del botón: qué dice y adónde lleva. */
export function footerLabel(s: FooterStatus): string {
  const where: Record<Exclude<FooterTarget, null>, string> = {
    inbox: 'abrir «Te necesita»',
    tasks: 'abrir Tareas',
    settings: 'abrir Ajustes',
    gateways: 'abrir Pasarelas',
    system: 'abrir Sistema',
  };
  return s.target ? `${s.text}: ${where[s.target]}` : s.text;
}
