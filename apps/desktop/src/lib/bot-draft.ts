// Crear un agente describiéndolo en una frase (#1605): ejemplos, avisos, permisos en llano, plantillas
// parecidas y qué cambia entre dos propuestas. Sin interfaz; la conversación con el daemon está en
// bot-draft-session.svelte.ts.

import { normalizeShape } from './mascot.ts';
import { describeLook, editable, type EditedLook } from './mascotEdit.ts';
import type { BotDraft, BotDraftFailure, BotTemplate, EngineEntry, Plugin } from './types';

/** `MAX_BOT_DRAFT_PHRASE_CHARS` del protocolo. */
export const MAX_PHRASE = 600;

export const EXAMPLES = [
  'Que me resuma mis notas cada semana',
  'Que corrija mis correos sin cambiar mi tono',
  'Que busque novedades de mi sector y me las cuente',
  'Que prepare los menús y la lista de la compra',
] as const;

/**
 * El modelo corre en este equipo: lo que se le manda no sale de él. Ollama también sirve desde aquí modelos
 * de su nube (`…:cloud`, `…-cloud`), y sin saber cuál es el modelo no se puede prometer.
 */
export function onThisDevice(entry: EngineEntry, model: string | undefined): boolean {
  if (!['ollama', 'lm-studio'].includes(entry.id) || !model || /[-:]cloud$/i.test(model)) return false;
  try {
    return ['localhost', '127.0.0.1', '[::1]'].includes(new URL(entry.base_url ?? entry.default_base_url ?? '').hostname);
  } catch {
    return false;
  }
}

/** Qué IA lo va a proponer, qué se le manda y qué gasta. `entry` es `motor` o `motor:modelo`. */
export function costNote(entry: string, engines: readonly EngineEntry[], adjusting = false): string {
  const [id, ...rest] = entry.split(':');
  const engine = engines.find((candidate) => candidate.id === id);
  const name = [engine?.display_name ?? id, rest.join(':')].filter(Boolean).join(' · ');
  if (engine && onThisDevice(engine, rest.join(':'))) return `Lo propone ${name}, en este equipo: no gasta dinero ni sale nada de aquí.`;
  const spends = engine?.kind === 'cli' ? 'gasta una consulta de tu cuenta' : 'gasta una consulta, que tu proveedor puede cobrarte';
  return `Lo propone ${name}: ${spends}. Se le envían ${adjusting ? 'tus frases, esta propuesta' : 'tu frase'}, los nombres y descripciones de tus habilidades y los nombres de tus complementos y de tus IA.`;
}

/** Motores que valen de auxiliar general, pero no para esto: el daemon los rechaza. */
export const cannotPropose = (entry: string) => entry.split(':')[0] === 'codex-app';

export interface FailureText {
  title: string;
  text: string;
  /** Se arregla en Ajustes → Modelos auxiliares. */
  models?: boolean;
}

export function failureText(reason: BotDraftFailure, detail?: string): FailureText {
  switch (reason) {
    case 'no_engine': return { title: 'Falta elegir qué IA lo propone', text: 'Todavía no has elegido un modelo auxiliar, así que no he llamado a ninguna IA.', models: true };
    case 'engine_changed': return { title: 'Ha cambiado la IA que lo propone', text: 'El modelo auxiliar ya no es el que te decía aquí, así que no he enviado nada. Mira cuál es ahora y vuelve a pedirlo.', models: true };
    case 'engine_unavailable': return { title: 'La IA elegida no está disponible', text: 'No he podido usar tu modelo auxiliar.', models: true };
    case 'quota': return { title: 'Esa IA ha llegado a su límite', text: 'Tu cuenta no admite más consultas por ahora. Espera a que se renueve o elige otro modelo auxiliar.', models: true };
    case 'timeout': return { title: 'Ha tardado demasiado', text: 'La IA no ha contestado a tiempo y he dejado de esperar.' };
    // Solo trae explicación si el cambio no cabía.
    case 'malformed': return detail ? { title: 'Ese cambio no cabe', text: '' } : { title: 'La respuesta no se entiende', text: 'La IA ha contestado algo que no es una propuesta y lo he descartado.' };
    case 'cancelled': return { title: 'Cancelado', text: 'He parado la propuesta.' };
    case 'rejected': return { title: 'omaBOT no lo ha admitido', text: 'No he llamado a ninguna IA.' };
    case 'lost': return { title: 'Se ha perdido la respuesta', text: 'La conexión con omaBOT ha fallado mientras esperaba.' };
    default: return { title: 'No ha salido', text: 'La IA ha fallado al preparar la propuesta.' };
  }
}

export interface PermissionInfo {
  label: string;
  /** Qué se le permite de verdad: lo dice la app, no el modelo. */
  allows: string;
  sensitive?: boolean;
}

const PERMISSIONS: Record<string, PermissionInfo> = {
  web: { label: 'Buscar en internet', allows: 'Busca y lee páginas públicas.' },
  browser: { label: 'Usar un navegador', allows: 'Abre un navegador propio en los sitios permitidos. Los formularios te los pregunta.' },
  memory: { label: 'Recordar cosas', allows: 'Guarda apuntes de una conversación a otra. Puedes verlos y borrarlos.' },
  attach_file: { label: 'Adjuntar ficheros', allows: 'Añade a sus respuestas ficheros de su carpeta de trabajo.' },
  page_publish: { label: 'Publicar páginas', allows: 'Publica páginas en sus canales de omaBOT.' },
  work_inbox_v1: { label: 'Rellenar tu bandeja de trabajo', allows: 'Actualiza la bandeja de trabajo con la lista que obtiene de su origen.' },
  channel_post: { label: 'Escribir en canales', allows: 'Escribe por su cuenta en los canales de omaBOT.' },
  local_notes: { label: 'Leer tus notas', allows: 'Lee las notas de la carpeta configurada en omaBOT.', sensitive: true },
  skills: { label: 'Usar habilidades', allows: 'Usa las habilidades que le actives y te propone otras.' },
  coordination: { label: 'Coordinar al equipo', allows: 'Reparte trabajo y pregunta a otros agentes.', sensitive: true },
  worker: { label: 'Informar de sus encargos', allows: 'Cierra lo que le encargue otro agente con un informe.' },
  dev: { label: 'Programar', allows: 'Cambia código en su carpeta y propone los cambios. Nunca los fusiona.', sensitive: true },
  review: { label: 'Revisar código', allows: 'Comenta los cambios de código de otro agente.' },
  background: { label: 'Órdenes largas', allows: 'Lanza órdenes en tu equipo y sigue mientras terminan.', sensitive: true },
  secrets: { label: 'Pedirte claves', allows: 'Te pide claves con una tarjeta privada. Van al llavero.', sensitive: true },
  vault: { label: 'Usar tus cuentas guardadas', allows: 'Pide usar una cuenta de la bóveda sin ver la contraseña.', sensitive: true },
};

/** Sin valor, es algo que esta app no conoce: no se ofrece, porque no se podría explicar. */
export function permissionInfo(capability: string, plugins: readonly Pick<Plugin, 'id' | 'display_name'>[]): PermissionInfo | undefined {
  if (Object.hasOwn(PERMISSIONS, capability)) return PERMISSIONS[capability];
  const plugin = plugins.find(({ id }) => capability === `plugin:${id}`);
  return plugin && { label: plugin.display_name, allows: 'Usa este complemento con su cuenta conectada.', sensitive: true };
}

/** Lo que pide la propuesta y se puede enseñar ahora. Un complemento retirado deja de estar. */
export function visibleNeeds(draft: Pick<BotDraft, 'permissions'>, plugins: readonly Pick<Plugin, 'id' | 'display_name'>[]) {
  return draft.permissions.flatMap((need) => {
    const info = permissionInfo(need.capability, plugins);
    return info ? [{ ...need, info }] : [];
  });
}

export function draftLook(draft: Pick<BotDraft, 'mascot'>): EditedLook {
  return editable({ ...normalizeShape(draft.mascot), color: draft.mascot.color });
}

export interface DraftChange {
  label: string;
  before: string;
  after: string;
}

/** Qué cambia de una propuesta a otra, con palabras de la app. */
export function draftChanges(before: BotDraft, after: BotDraft, names: { engine: (id: string) => string; permission: (id: string) => string }): DraftChange[] {
  const list = (items: string[], none: string) => items.join(', ') || none;
  const text = (value: string) => value.trim();
  const rows = (draft: BotDraft): [string, string][] => [
    ['Nombre', draft.name],
    ['Aspecto', describeLook(draftLook(draft))],
    ['Personalidad', text(draft.soul)],
    ['Instrucciones', text(draft.instructions)],
    ['IA', names.engine(draft.engine)],
    ['Habilidades', list([...draft.skills].sort(), 'Ninguna')],
    ['Permisos que pediría', list(draft.permissions.map((p) => names.permission(p.capability)).sort(), 'Ninguno')],
  ];
  const now = rows(after);
  return rows(before).flatMap(([label, old], i) => old === now[i][1] ? [] : [{ label, before: old, after: now[i][1] }]);
}

/** Raíces de palabras de cada oficio, sin tildes. */
const TOPICS: Record<string, readonly string[]> = {
  organizer: ['agenda', 'semana', 'reunion', 'calendario', 'organiza', 'ordena', 'pendiente', 'bandeja', 'recordator'],
  assistant: ['ayud', 'dia', 'lista', 'resum', 'nota', 'tarea'],
  writer: ['corri', 'correo', 'redact', 'escrib', 'texto', 'tono', 'anunci', 'publicac', 'ortograf', 'carta', 'boletin'],
  researcher: ['busca', 'busque', 'investig', 'novedad', 'noticia', 'fuente', 'compar', 'sector', 'internet', 'preci'],
  analyst: ['dato', 'hoja', 'calculo', 'venta', 'grafic', 'numero', 'factura', 'gasto', 'excel', 'cuentas'],
  home: ['menu', 'compra', 'casa', 'cocin', 'receta', 'limpi', 'familia', 'comida', 'plantas'],
  companion: ['charla', 'habla', 'conversa', 'compan', 'anim', 'cuento'],
  tutor: ['aprend', 'estudi', 'explica', 'ensen', 'examen', 'idioma', 'ingles', 'deberes', 'practica'],
  developer: ['program', 'codigo', 'aplicacion', 'bug', 'script'],
  reviewer: ['revis', 'codigo', 'cambios'],
  planner: ['plan', 'proyecto', 'pasos', 'fases', 'lanzamiento'],
  coordinator: ['coordin', 'equipo', 'repart', 'deleg'],
};
const fold = (text: string) => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
const words = (text: string) => fold(text).match(/[\p{L}\p{N}]+/gu) ?? [];

/** Las plantillas que más se parecen a lo que pide; si ninguna, las primeras del catálogo. */
export function nearestTemplates(phrase: string, templates: readonly BotTemplate[], count = 3): BotTemplate[] {
  const asked = words(phrase);
  const score = (template: BotTemplate) => {
    const topics = Object.hasOwn(TOPICS, template.id) ? TOPICS[template.id] : [];
    const own = new Set(words(`${template.name} ${template.blurb}`).filter((word) => word.length > 3));
    return asked.reduce((sum, word) => sum + (topics.some((topic) => word.startsWith(topic)) ? 2 : 0) + (own.has(word) ? 1 : 0), 0);
  };
  return templates.map((template, i) => ({ template, i, score: score(template) }))
    .sort((a, b) => b.score - a.score || a.i - b.i)
    .slice(0, count)
    .map(({ template }) => template);
}
