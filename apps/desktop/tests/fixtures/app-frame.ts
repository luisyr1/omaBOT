/** Marco de la app (#545): `App.svelte` real con un equipo ficticio amplio y un puente Tauri simulado. */
import '@fontsource/nunito/latin-500.css';
import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '@fontsource/jetbrains-mono/latin-400.css';
import { mount } from 'svelte';
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import App from '../../src/App.svelte';
import { initSkin, setSkin, updateOmarchyTheme } from '../../src/lib/skin';
import { omarchyTheme } from '../../src/lib/omarchyTheme';
import { setLanguagePreference } from '../../src/lib/i18n';
import { store } from '../../src/lib/store.svelte';
import { designDaemon } from './bot-design';
import type { Bot, Channel } from '../../src/lib/types';
import { version as appVersion } from '../../package.json';

// Los textos que se comprueban son los españoles, sea cual sea el idioma del equipo.
setLanguagePreference('es');
const query = new URLSearchParams(location.search);
/** `piel`: noche, grafito, calido u omarchy (tema claro). `equipo=vacio`: solo el principal y nada pendiente. */
const skin = query.get('piel') ?? 'noche';
const alone = query.get('equipo') === 'vacio';
/** `dormido`: la app se abre con Redactor esperando a que se reinicie su límite de uso. */
const asleep = query.has('dormido');
const now = Date.now();

const mascot = (color: string, kind: string) => ({ kind, material: 'mixto', eyes: 'pastillas', gaze: 'frente', color });
const team = [
  { id: 'coordi', name: 'Coordi', template: 'coordinator', state: 'thinking', color: '#7aa2f7', kind: 'gota' },
  { id: 'redactor', name: 'Redactor', template: 'writer', state: 'working', color: '#9ece6a', kind: 'nube' },
  { id: 'investigador', name: 'Investigador', template: 'researcher', state: 'idle', color: '#bb9af7', kind: 'hexagono' },
  { id: 'programador', name: 'Programador', template: 'developer', state: 'waiting_approval', color: '#e0af68', kind: 'cuadrado' },
  { id: 'asistente', name: 'Asistente de documentación', template: 'assistant', state: 'error', color: '#7dcfff', kind: 'circulo' },
].slice(0, alone ? 1 : undefined);
const bots = team.map((b, i) => ({
  id: b.id, name: b.name, template: b.template, is_front: i === 0, engine: 'default', mascot_seed: 21 + i,
  created_at_ms: now - 86_400_000, channel_id: i === 0 ? 'canal-general' : `canal-${b.id}`,
  capabilities: ['memory'], mascot: mascot(b.color, b.kind),
}));
const channels = [
  { id: 'canal-general', name: 'general', created_at_ms: now, members: [] },
  ...(alone ? [] : [
    { id: 'canal-boletin', name: 'boletín', created_at_ms: now, members: ['redactor', 'investigador'] },
    { id: 'canal-web', name: 'web', created_at_ms: now, members: ['programador', 'redactor', 'asistente'], description: 'La página nueva' },
  ]),
  ...bots.slice(1).map((b) => ({ id: b.channel_id, name: b.id, created_at_ms: now, bot_id: b.id, members: [b.id] })),
];
const say = (channel: string, bot: string | null, text: string, ago: number) => ({
  id: `m-${channel}-${ago}`, channel_id: channel, text, created_at_ms: now - ago * 60_000,
  author: bot ? { kind: 'bot', bot_id: bot } : { kind: 'human' },
});
const messages: Record<string, unknown[]> = alone ? {} : {
  'canal-general': [
    say('canal-general', null, '¿Puedes preparar el boletín de esta semana?', 9),
    say('canal-general', 'coordi', 'Hecho el reparto: **Investigador** busca los temas y **Redactor** escribe. Te aviso con el borrador.', 8),
    say('canal-general', null, 'Perfecto. Que no pase de una página.', 3),
  ],
  'canal-boletin': [say('canal-boletin', 'redactor', 'El borrador ya tiene titular y tres noticias', 5)],
  'canal-web': [say('canal-web', 'programador', 'He cambiado el orden de la portada', 20)],
};
const tasks = alone ? [] : [
  { id: 't1', title: 'Escribir el boletín', state: 'in_progress', assigned_bot_id: 'redactor', created_at_ms: now - 500_000, updated_at_ms: now },
  { id: 't2', title: 'Buscar tres temas', state: 'assigned', assigned_bot_id: 'investigador', created_at_ms: now - 600_000, updated_at_ms: now },
];
let attention = alone ? [] : [
  { key: 'question:q1', kind: 'question', source: 'ask_human', title: '¿Incluyo la agenda del jueves?', detail: 'Cabe si quito una noticia.', bot_id: 'redactor', ref_id: 'q1', urgency: 'normal', options: ['Sí', 'No'], created_at_ms: now - 60_000 },
];
const suggestions = alone ? [] : [
  { id: 's1', bot_id: 'coordi', kind: 'task', title: 'Repasar el boletín cada viernes', detail: 'Llevas tres semanas pidiéndolo el mismo día.', state: 'pending', created_at_ms: now },
];
const routine = (id: string, name: string, enabled: boolean) => ({
  id, bot_id: 'coordi', name, enabled, instruction: 'Resume lo pendiente', catch_up: false,
  trigger: { kind: 'cron', expr: '0 9 * * 1' }, next_run_ms: now + 86_400_000, updated_at_ms: now,
});
let routines = alone ? [] : [routine('r1', 'Parte de la mañana', true), routine('r2', 'Repaso del viernes', false)];

const pages = [
  { id: 'p-doc', title: 'Propuesta para Ejemplo S. L.', version: 3, markdown: `# Propuesta para Ejemplo S. L.

Preparamos una propuesta de **mantenimiento anual** para la web y el correo.

## Qué incluye

- Revisión mensual
- Copias de seguridad diarias

| Servicio | Precio |
| --- | --- |
| Web | 240 € |
| Correo | 60 € |

> Si os encaja, firmamos antes del 15 de enero.
` },
  { id: 'p-hoja', title: 'Presupuesto 2027', version: 1, markdown: '```csv\nConcepto,Unidades,Precio,Total\nWeb,12,240,=B2*C2\nCorreo,12,60,=B3*C3\n```' },
];
/** Lo que respondería el daemon a un CSV ficticio con una baja y un correo repetido. */
const contactRows = [
  [2, 'unique', 'Única o primera aparición', true, 'El archivo indica permiso y no consta baja.', 1],
  [3, 'exact_duplicate', 'Duplicado exacto', true, 'El archivo indica permiso y no consta baja. Repite una fila anterior: es el mismo contacto.', 1],
  [4, 'uncertain_match', 'Coincidencia dudosa', true, 'El archivo indica permiso y no consta baja. Otra fila tiene el mismo correo y datos distintos: revísalas.', 2],
  [5, 'unique', 'Única o primera aparición', false, 'Consta una baja en esta fila o en otra con el mismo correo.', null],
].map(([row, kind, label, eligible, reason, position]) => ({
  row, class: kind, class_label: label, eligible, exclusion_cause: eligible ? null : 'unsubscribed', reason, position,
}));
const contacts = {
  rows: contactRows, missing_columns: [{ column: 'interés', effect: 'los aptos salen en el orden del archivo.' }],
  unique_contacts: 3, exact_duplicates: 1, uncertain_rows: 1, excluded_rows: 1, eligible_contacts: 2,
  ranking: 'Orden de los aptos: orden de fila, porque no hay columnas de interés ni de fecha.',
  possible_matches: [{ first_row: 2, second_row: 4 }], possible_matches_truncated: false, eligible_csv: 'Correo\r\nana@example.com\r\n',
};
const period = (clicks: number, impressions: number) => ({
  clicks, impressions, sources: [], duplicate_rows: [], ctr: { estado: 'value', valor: clicks / impressions },
});
const searchRow = (name: string, before: [number, number], after: [number, number], flags = {}) => ({
  key: { query: name, page: null, device: null, country: null }, previous: period(...before), current: period(...after),
  ctr_change_points: { estado: 'value', valor: (after[0] / after[1] - before[0] / before[1]) * 100 },
  clicks_change_relative: { estado: 'value', valor: (after[0] - before[0]) / before[0] },
  small_sample: false, high_volume_low_ctr: false, clicks_decline: false, ...flags,
});
const searchEvaluation = {
  report: { total_comparisons: 3, competition_available: false, possible_internal_competition: [], comparisons: [
    searchRow('zapatillas de correr', [420, 9800], [260, 9400], { clicks_decline: true }),
    searchRow('regalos originales', [31, 12400], [28, 14200], { high_volume_low_ctr: true }),
    searchRow('mochila ligera', [55, 1800], [88, 2300]),
  ] },
  unevaluated_segments: [],
};

/** La espera, como la apunta omabotd en la actividad del turno. */
const waitEntry = (turn: string, result?: string) => ({
  id: 77, ts_ms: now, bot_id: 'redactor', turn_id: turn, kind: 'tool', tool: 'engine_usage_limit', source: 'engine',
  args: 'límite de uso del motor: espera 60 min y sigue en la misma sesión. usage limit reached', duration_ms: 3_600_000, result,
});

const send = (payload: Record<string, unknown>) => emit('omabot:event', payload);

/** `disenador`: agentes que diseña otro agente (#1771); ver `bot-design.ts`. */
const designer = query.has('disenador')
  ? designDaemon(query.get('disenador') ?? '', bots as unknown as Bot[], channels as unknown as Channel[], send, messages) : undefined;

/** Lo que la app ha pedido exportar. */
const exported: Record<string, unknown>[] = [];

interface WorkRequest { item_id: string; action: string; requested_at_ms: number; failure?: string }
/** Encargos que han llegado a omabotd desde la bandeja, uno por pulsación atendida. */
const workAsks: string[] = [];
/** `work_inbox_ask` se queda sin responder hasta que se suelta. */
let workGate: Promise<void> | undefined;
let openWorkGate = () => {};
let workInboxes = [['coordi', 63], ['redactor', 2]].map(([bot_id, count]) => ({
  bot_id: String(bot_id), revision: 1, updated_at_ms: now,
  items: Array.from({ length: Number(count) }, (_, i) => ({ id: i === 2 ? '#42' : `t${i}`, title: `Tarea ${i + 1} de ${bot_id}`, state: 'pending', priority: 'normal' })),
  requests: [] as WorkRequest[],
}));
async function reply(req: Record<string, unknown>) {
  const designed = await designer?.reply(req);
  if (designed) return designed;
  // `bandeja`: listas de trabajo que han publicado dos bots (#1777).
  if (query.has('bandeja') && req.type === 'work_inbox_list') return { type: 'work_inbox_list', sources: workInboxes.map(({ items, requests: _, ...source }) => ({ ...source, count: items.length })) };
  if (query.has('bandeja') && req.type === 'work_inbox_get') return { type: 'work_inbox', inbox: workInboxes.find((inbox) => inbox.bot_id === req.bot_id) ?? null };
  if (query.has('bandeja') && req.type === 'work_inbox_ask') {
    workAsks.push(`${req.bot_id}:${req.item_id}:${req.action}`);
    await workGate;
    const inbox = workInboxes.find((entry) => entry.bot_id === req.bot_id);
    if (!inbox?.items.some((item) => item.id === req.item_id)) throw 'Esa tarea ya no está en la última lista del bot.';
    inbox.requests = [...inbox.requests.filter((r) => r.item_id !== req.item_id), { item_id: String(req.item_id), action: String(req.action), requested_at_ms: now }];
    return { type: 'work_inbox', inbox: structuredClone(inbox) };
  }
  if (String(req.type).startsWith('export_office_report')) {
    exported.push(req);
    return { file: { source: 'workspace', path: 'borrador.docx' }, name: 'borrador.docx', size: 10, warnings: [] };
  }
  if (req.type === 'get_bot_files') return { bot: bots.find(b => b.id === req.bot_id), files: ['SOUL.md', 'AGENTS.md'].map(name => ({ name, content: '', exists: false, max_bytes: 16384, path: '' })) };
  if (req.type === 'update_bot' || req.type === 'update_bot_checked' || req.type === 'update_bot_composite') {
    const bot = bots.find((b) => b.id === req.id)!;
    Object.assign(bot, { name: req.name });
    return { bot: structuredClone(bot) };
  }
  if (req.type === 'list_routines') return { routines };
  if (req.type === 'set_routine_enabled') {
    routines = routines.map((r) => (r.id === req.id ? { ...r, enabled: req.enabled === true } : r));
    const changed = routines.find((r) => r.id === req.id);
    setTimeout(() => void send({ type: 'routine_changed', routine: changed }), 0);
    return { routine: changed };
  }
  if (req.type === 'list_channel_pages') return { pages: alone ? [] : pages.map(({ markdown: _, ...page }) => page) };
  if (req.type === 'get_channel_page') return { page: pages.find((page) => page.id === (req.page_id ?? req.id)) };
  if (req.type === 'review_contacts_csv') return { review: contacts };
  if (req.type === 'search_report_evaluate') return searchEvaluation;
  if (req.type === 'search') return { hits: [], took_ms: 3 };
  if (req.type === 'bot_timeline') return { entries: asleep && req.bot_id === 'redactor' ? [waitEntry('turno-dormido')] : [] };
  if (req.type === 'list_messages') {
    return {
      messages: messages[String(req.channel)] ?? [],
      active_replies: asleep && req.channel === 'canal-redactor' ? [{ bot_id: 'redactor', turn_id: 'turno-dormido' }] : [],
    };
  }
  return {
    tasks, items: attention, snoozes: [], plugins: [], questions: [], templates: [], groups: [],
    unread: alone ? [] : [{ channel_id: 'canal-boletin', unread: 2 }, { channel_id: 'canal-investigador', unread: 1 }],
    review_rules: [], proposals: [], grants: [], suggestions, queue: [], briefs: [], messages: [],
    active_replies: [], skills: [], routines, files: [], entries: [], reactions: [], dispatches: [], engines: [], default_engine: 'claude',
  };
}

/** `escritorio`: la app cree que está en Tauri, y cuenta las veces que se cierra la ventana. */
let destroyed = 0;
if (query.has('escritorio')) Object.assign(window, { isTauri: true });
mockWindows('main');
mockIPC((command, args) => {
  if (command === 'visibility') return true;
  if (command === 'connection') return { state: 'connected', socket: 'simulado', capabilities: ['set_routine_enabled', 'bot_update_checked', 'bot_update_composite', ...(query.has('anterior') ? [] : ['work_inbox_ask', ...(designer?.capabilities ?? [])])] };
  if (command === 'status') {
    return { type: 'status', daemon_version: appVersion, protocol_version: 1, uptime_ms: 1, bots: bots.length, channels: channels.length, default_engine: 'claude' };
  }
  if (command === 'list_bots') return structuredClone(bots);
  if (command === 'list_channels') return structuredClone(channels);
  if (command === 'bot_states') return team.map(({ id, state }) => ({ bot_id: id, state: alone ? 'idle' : asleep && id === 'redactor' ? 'sleeping' : state }));
  if (command === 'list_messages') {
    const name = String((args as { channel?: string })?.channel ?? '');
    return messages[channels.find((c) => c.name === name || c.id === name)?.id ?? ''] ?? [];
  }
  if (command === 'plugin:window|destroy') return void (destroyed += 1);
  if (command === 'request') return reply((args as { req: Record<string, unknown> }).req);
  return undefined;
}, { shouldMockEvents: true });

const plan = (done: number) => ['Buscar', 'Repartir', 'Escribir', 'Revisar', 'Entregar'].map((text, i) => (
  { text, status: i < done ? 'completed' : i === done ? 'in_progress' : 'pending' }));

Object.assign(window, {
  __frame: {
    store,
    design: designer?.control,
    exported,
    destroyed: () => destroyed,
    /** Borra un bot como lo haría otra ventana: su lista desaparece con él. */
    deleteBot: (id: string) => {
      workInboxes = workInboxes.filter((inbox) => inbox.bot_id !== id);
      return send({ type: 'bot_deleted', bot_id: id });
    },
    workAsks,
    holdWorkAsks: () => { workGate = new Promise((resolve) => { openWorkGate = resolve; }); },
    releaseWorkAsks: () => { openWorkGate(); workGate = undefined; },
    /** El bot cambia una tarea y publica, o termina sin hacerlo (`failure`). */
    settleWork: (id: string, item: string, change: { state?: string; failure?: string }) => {
      workInboxes = workInboxes.map((inbox) => inbox.bot_id !== id ? inbox : {
        ...inbox,
        revision: inbox.revision + (change.state ? 1 : 0),
        items: inbox.items.map((entry) => entry.id === item && change.state ? { ...entry, state: change.state } : entry),
        requests: change.failure ? inbox.requests.map((r) => r.item_id === item ? { ...r, failure: change.failure } : r) : inbox.requests.filter((r) => r.item_id !== item),
      });
      const { revision, items } = workInboxes.find((inbox) => inbox.bot_id === id)!;
      return send({ type: 'work_inbox_updated', bot_id: id, revision, count: items.length });
    },
    closeWindow: () => emit('tauri://close-requested'),
    /** Pasos terminados del plan de un bot. */
    plan: (bot: string, done: number) => send({ type: 'turn_plan', bot_id: bot, message_id: `turno-${bot}`, steps: plan(done) }),
    state: (bot: string, state: string) => send({ type: 'bot_state_changed', bot_id: bot, state }),
    send, waitEntry,
    /** Deja la bandeja con `n` peticiones. */
    async attention(n: number) {
      attention = Array.from({ length: n }, (_, i) => ({
        key: `question:q${i}`, kind: 'question', source: 'ask_human', title: `Pregunta ${i + 1}`, detail: '', bot_id: 'redactor',
        ref_id: `q${i}`, urgency: 'normal', options: ['Sí', 'No'], created_at_ms: now - i,
      }));
      await store.loadAttention();
    },
  },
});

localStorage.setItem('omabot.skin', skin);
if (skin === 'omarchy') {
  updateOmarchyTheme(omarchyTheme({ colors: {
    background: '#f4f4f5', foreground: '#18181b', accent: '#6d28d9', muted: '#52525b', lighter_background: '#ffffff', dark_background: '#e9e9ec',
  } }));
}
initSkin();
setSkin(skin as Parameters<typeof setSkin>[0]);
const target = document.querySelector<HTMLElement>('#app');
if (!target) throw new Error('Falta el contenedor');
mount(App, { target });
