// Vistas de trabajo reales con un puente de mentira y datos ficticios. `?view=` elige la vista,
// `?skin=` la piel y `?state=` el caso (vacío, carga, error). La usan tests/work-views.browser.ts
// y las capturas a mano.
import { mockIPC } from '@tauri-apps/api/mocks';
import { mount, tick } from 'svelte';
import { campaignPage } from './page-campaign.ts';
import '../../src/app.css';
import type { AttentionItem, Dispatch, Routine, Task, UsageReport, UsageTotals } from '../../src/lib/types';

const params = new URLSearchParams(location.search);
const view = params.get('view') ?? 'inbox';
const state = params.get('state') ?? '';
const skin = params.get('skin');
if (skin) document.documentElement.dataset.skin = skin;
document.getElementById('app')!.style.cssText = 'display:grid;grid-template-columns:minmax(0,1fr);grid-template-rows:minmax(0,1fr)';

const now = Date.now();
const MIN = 60_000;
const HOUR = 60 * MIN;
const never = new Promise<never>(() => {});
const bots = [
  { id: 'nora', name: 'Nora', role: 'coordinator', is_front: true, engine: 'claude', mascot: { kind: 'circulo', material: 'solido', eyes: 'pastillas', color: '#7aa2f7' }, mascot_seed: 3, created_at_ms: 1, channel_id: 'general' },
  { id: 'iris', name: 'Iris', role: 'developer', engine: 'codex', mascot: { kind: 'hexagono', material: 'mixto', eyes: 'puntos', color: '#9ece6a' }, mascot_seed: 11, created_at_ms: 1, channel_id: 'c-iris' },
  { id: 'bruno', name: 'Bruno', role: 'office', engine: 'claude', mascot: { kind: 'gota', material: 'solido', eyes: 'rendija', color: '#ff9e64' }, mascot_seed: 27, created_at_ms: 1, channel_id: 'c-bruno' },
  { id: 'lupa', name: 'Lupa', role: 'reviewer', engine: 'gemini', mascot: { kind: 'rombo', material: 'trazo', eyes: 'uno', color: '#bb9af7' }, mascot_seed: 40, created_at_ms: 1, channel_id: 'c-lupa' },
];

const attention: AttentionItem[] = [
  { key: 'question:q1', kind: 'approval', title: 'Quiere enviar el resumen semanal por correo a tres personas', detail: 'Para: equipo de ventas (3 personas)\nAsunto: Resumen de la semana', bot_id: 'bruno', ref_id: 'q1', urgency: 'high', options: ['Permitir', 'Denegar'], created_at_ms: now - 3 * MIN },
  { key: 'question:q2', kind: 'question', title: '¿Qué fecha pongo en la propuesta de Ejemplo S. L.?', bot_id: 'nora', ref_id: 'q2', urgency: 'normal', options: ['Viernes 15', 'Lunes 18'], created_at_ms: now - 12 * MIN },
  { key: 'task_failed:t9:1:1', kind: 'task_failed', title: 'Tarea fallida: Descargar las facturas de noviembre', bot_id: 'iris', task_id: 't9', ref_id: 't9', urgency: 'normal', created_at_ms: now - 40 * MIN },
  { key: 'proposal:r1', kind: 'proposal', source: 'routine', title: 'Rutina propuesta: repasar la agenda cada mañana a las 8:30', detail: 'Cada mañana leería tu agenda y te dejaría aquí un resumen corto.', bot_id: 'nora', ref_id: 'r1', urgency: 'normal', created_at_ms: now - 2 * HOUR },
  { key: 'disk_low', kind: 'disk_low', title: 'Quedan 4 GB libres en la carpeta de datos', urgency: 'normal', created_at_ms: now - 5 * HOUR },
];
/** Tarea que omaBOT paró porque su turno no daba señales (#1649). */
const stalled: AttentionItem = { key: 'task_failed:t1:1', kind: 'task_failed', source: 'stuck_turn', title: 'Tarea parada: Preparar el informe de ventas de noviembre',
  detail: 'omaBOT cortó el turno: el modelo no daba señales y nadie contestó a los dos avisos de omaBOT. Lo hecho se conserva; puedes retomarla.',
  bot_id: 'bruno', task_id: 't1', ref_id: 't1', urgency: 'normal', created_at_ms: now - 6 * MIN };
const questions = [
  { id: 'q1', bot_id: 'bruno', kind: 'approval', state: 'pending', text: attention[0].title, options: attention[0].options, created_at_ms: now - 3 * MIN },
  { id: 'q2', bot_id: 'nora', kind: 'question', state: 'pending', text: attention[1].title, options: attention[1].options, created_at_ms: now - 12 * MIN },
];

const task = (id: string, title: string, taskState: string, bot: string | undefined, ago: number, more: Partial<Task> = {}): Task =>
  ({ id, title, state: taskState, assigned_bot_id: bot, created_at_ms: now - ago - HOUR, updated_at_ms: now - ago, ...more }) as Task;
const tasks: Task[] = [
  task('t1', 'Preparar el informe de ventas de noviembre', 'in_progress', 'bruno', 4 * MIN, { note: { text: 'Ya tengo las cifras; faltan los gráficos.', bot_id: 'bruno', at_ms: now - 4 * MIN } }),
  task('t2', 'Ordenar la carpeta de contratos', 'pending', undefined, 30 * MIN),
  task('t3', 'Página de contacto con mapa', 'in_review', 'iris', 18 * MIN, { pr_number: 42, repo: 'ejemplo/web', issue_number: 31, branch: 'bot/pagina-de-contacto' }),
  task('t4', 'Avisar cuando falle una copia', 'awaiting_merge', 'iris', 50 * MIN, { pr_number: 40, repo: 'ejemplo/web', issue_number: 28, branch: 'bot/avisar-copias' }),
  task('t5', 'Comparar tres proveedores de envíos', 'in_progress', 'nora', 70 * MIN),
  task('t6', 'Corregir los textos del folleto', 'changes_requested', 'bruno', 90 * MIN, { pr_number: 39, repo: 'ejemplo/web' }),
  task('t7', 'Traducir la guía de bienvenida', 'assigned', 'lupa', 2 * HOUR),
  task('t8', 'Actualizar la lista de precios', 'merged', 'iris', 26 * HOUR, { pr_number: 35, repo: 'ejemplo/web' }),
  task('t9', 'Descargar las facturas de noviembre', 'failed', 'iris', 28 * HOUR),
];
const dispatches: Record<string, Dispatch[]> = {
  t5: [{ id: 'd5', task_id: 't5', bot_id: 'nora', attempt: 1, state: 'done', started_at_ms: now - 2 * HOUR, ended_at_ms: now - 70 * MIN,
    summary: 'Envíos Norte sale más barato por debajo de 5 kg; a partir de ahí gana Ruta Sur. El tercero no cubre islas.', next: 'Pedir a Ruta Sur un precio cerrado para 200 envíos al mes.' }],
  t9: [{ id: 'd9', task_id: 't9', bot_id: 'iris', attempt: 2, state: 'failed', started_at_ms: now - 29 * HOUR, ended_at_ms: now - 28 * HOUR, summary: 'La web del proveedor pide volver a entrar.' }],
} as Record<string, Dispatch[]>;

/** Hora local dentro de `days` días. */
const at = (days: number, hour: number, minute: number) => new Date(now + days * 24 * HOUR).setHours(hour, minute, 0, 0);
const routine = (id: string, name: string, bot: string, expr: string, more: Partial<Routine> = {}): Routine => ({
  id, name, bot_id: bot, enabled: true, instruction: 'Repasa la agenda y deja un resumen corto.', trigger: { kind: 'cron', expr }, catch_up: true,
  created_at_ms: 1, updated_at_ms: 1, ...more,
}) as Routine;
let routines: Routine[] = [
  routine('r1', 'Resumen de la mañana', 'nora', '30 8 * * 1-5', { next_run_ms: at(1, 8, 30), last_run_ms: at(0, 8, 30) - 24 * HOUR, last_status: 'ok' }),
  routine('r2', 'Revisar el correo de pedidos', 'bruno', '0 */2 * * *', { next_run_ms: now + 47 * MIN, last_run_ms: now - 73 * MIN, last_status: 'silent' }),
  routine('r3', 'Copia de la lista de precios', 'iris', '0 9 * * 1', { enabled: false, last_run_ms: now - 200 * HOUR, last_status: 'failed' }),
  routine('r4', 'Comprobar los enlaces de la web', 'iris', '15 7,19 * * *', { next_run_ms: at(1, 7, 15) }),
];

const totals = (turns: number, input: number, output: number, cost?: number): UsageTotals => ({
  turns, input_tokens: input, output_tokens: output, cache_read_tokens: input * 6, cache_write_tokens: input, cost_micros: cost,
  unpriced: cost == null ? turns : 0, duration_ms: turns * 95_000,
});
const dayKey = (i: number) => new Date(now - i * 24 * HOUR).toISOString().slice(0, 10);
function usage(range: 'day' | 'week' | 'month', group: 'engine' | 'bot' | 'day'): UsageReport {
  const days = [180, 420, 90, 0, 610, 330, 240];
  const rows = group === 'engine'
    ? [['claude', totals(48, 820_000, 96_000, 4_210_000)], ['codex', totals(31, 510_000, 62_000)], ['gemini', totals(9, 88_000, 7_400)]]
    : group === 'bot'
      ? [['nora', totals(36, 610_000, 71_000, 3_100_000)], ['iris', totals(31, 510_000, 62_000)], ['bruno', totals(12, 210_000, 25_000, 1_110_000)], ['lupa', totals(9, 88_000, 7_400)]]
      : days.map((k, i) => [dayKey(6 - i), totals(k ? Math.round(k / 24) + 1 : 0, k * 850, k * 150, k * 2_000)]).filter(([, t]) => (t as UsageTotals).turns);
  return {
    range, group_by: group, since_ms: now - 6 * HOUR, until_ms: now, total: totals(88, 1_418_000, 165_400, 4_210_000),
    rows: (rows as [string, UsageTotals][]).map(([key, value]) => ({ key, label: group === 'bot' ? bots.find((b) => b.id === key)!.name : key, totals: value })),
    budgets: [{ budget: { engine: 'claude', window: range, max_tokens: 1_200_000 }, label: 'claude', window_start_ms: now - 14 * HOUR, window_end_ms: now + 10 * HOUR,
      used: totals(48, 820_000, 96_000), used_fraction: 0.76, elapsed_fraction: 0.58 }],
    limits: [],
    ...(group === 'bot' && { origins: [
      { bot_id: 'nora', origin: 'person', turns: 14 }, { bot_id: 'nora', origin: 'system', turns: 16 }, { bot_id: 'nora', origin: 'event', turns: 6 },
      { bot_id: 'iris', origin: 'bot', turns: 27 }, { bot_id: 'iris', origin: 'system', turns: 4 },
      { bot_id: 'bruno', origin: 'person', turns: 12 }, { bot_id: 'lupa', origin: 'bot', turns: 9 },
    ] }),
  };
}
const approvalDays = Array.from({ length: 7 }, (_, i) => ({
  date: dayKey(6 - i), has_data: i !== 1, incomplete: false, human_received: [6, 0, 3, 4, 2, 7, 1][i], human_allowed: [5, 0, 2, 4, 2, 6, 1][i],
  human_denied: [1, 0, 1, 0, 0, 1, 0][i], human_expired: 0, human_pending: 0,
  human_coordinator_allowed: 0, human_coordinator_denied: 0, automatic_allowed: 19 + i, automatic_denied: 1,
  coordinator_received: 0, coordinator_allowed: 0, coordinator_denied: 0, coordinator_expired: 0,
}));

const DOC = `# Propuesta para Ejemplo S. L.

Preparamos una propuesta de mantenimiento anual para la web y el correo de la empresa.

## Qué incluye

Revisión mensual, copias de seguridad diarias y respuesta en menos de un día laborable. El precio es de 240 € al mes.

## Siguientes pasos

Si os encaja, firmamos antes del 15 de enero y empezamos el lunes siguiente.
`;
const SHEET = '```csv\nConcepto,Unidades,Precio,Total\nMantenimiento web,12,240,=B2*C2\nCorreo y copias,12,60,=B3*C3\nFormación,2,350,=B4*C4\nDescuento,1,-200,=B5*C5\n```';
const campaignVersions = [
  campaignPage(),
  campaignPage('1.000', '50', '5', 'Fuente: muestra-febrero.csv, fila 3. Fecha: 2026-02-02. Unidad: impresiones y clics diarios.'),
  campaignPage('0', '0', '5', 'Fuente: muestra-marzo.csv, fila 4. Fecha: 2026-03-03. Unidad: impresiones y clics semanales.'),
];
const pages = state === 'campaign' ? [
  { id: 'winter', title: 'Campaña Invierno', version: 1, markdown: campaignVersions[0] },
] : [
  { id: 'p1', title: 'Propuesta para Ejemplo S. L.', version: 3, markdown: DOC },
  { id: 'p2', title: 'Presupuesto 2027', version: 1, markdown: SHEET },
];

const calls: { type: string; [key: string]: unknown }[] = [];
let pendingAttention = state === 'parada' ? [stalled] : [...attention];
mockIPC(async (command, args) => {
  const req = (args as { req?: { type: string } & Record<string, any> })?.req;
  const type = req?.type ?? command;
  calls.push({ ...(req ?? {}), type });
  switch (type) {
    case 'plugin:event|listen': return 1;
    case 'open_url': throw 'E42 {error} || ??';
    case 'attention':
      if (state === 'carga') return never;
      if (state === 'error') throw new Error('fallo ficticio');
      return { type: 'attention', count: pendingAttention.length, items: pendingAttention, unread: [] };
    case 'answer_questions': pendingAttention = pendingAttention.filter((item) => !req!.ids.includes(item.ref_id)); return { questions: questions.filter((q) => req!.ids.includes(q.id)).map((q) => ({ ...q, state: 'answered' })) };
    case 'answer_question': pendingAttention = pendingAttention.filter((item) => item.ref_id !== req!.id); return { question: { id: req!.id, state: 'answered' } };
    case 'reject_routine_proposal': case 'accept_routine_proposal': pendingAttention = pendingAttention.filter((item) => item.key !== 'proposal:r1'); return { type: 'ok' };
    case 'resume_task': pendingAttention = pendingAttention.filter((item) => item.task_id !== req!.task_id); return { task: { ...tasks.find((t) => t.id === req!.task_id), state: 'in_progress' } };
    case 'dismiss_attention': pendingAttention = pendingAttention.filter((item) => item.key !== req!.key); return { type: 'ok' };
    case 'list_dispatches': return { dispatches: dispatches[req!.task_id] ?? [] };
    case 'list_task_bots': return { tasks: [
      { task_id: 't1', bot_id: 'bruno', place: 'stopped', since_ms: now - 23 * MIN, folder: '/datos/omabot/worktrees/t1' },
      { task_id: 't3', bot_id: 'iris', place: 'elsewhere', since_ms: now - 6 * MIN, folder: '/datos/omabot/worktrees/t4', other_task_id: 't4' },
      { task_id: 't5', bot_id: 'nora', place: 'here', since_ms: now - 4 * MIN, folder: '/datos/omabot/worktrees/t5' },
    ] };
    case 'list_routines':
      if (state === 'carga') return never;
      if (state === 'error') throw new Error('fallo ficticio');
      return { routines: state === 'vacio' ? [] : routines };
    case 'set_routine_enabled': routines = routines.map((r) => (r.id === req!.id ? { ...r, enabled: req!.enabled, updated_at_ms: r.updated_at_ms + 1 } : r)); return { routine: routines.find((r) => r.id === req!.id) };
    case 'list_routine_runs': return { runs: [
      { id: 'e1', routine_id: req!.id ?? req!.routine_id, status: 'ok', started_at_ms: now - 10 * HOUR, report: 'Dos reuniones y un plazo: la propuesta de Ejemplo S. L.' },
      { id: 'e2', routine_id: req!.id ?? req!.routine_id, status: 'failed', started_at_ms: now - 34 * HOUR, note: 'No había conexión.' },
    ] };
    case 'usage':
      if (state === 'carga') return never;
      if (state === 'error') throw new Error('fallo ficticio');
      { const report = usage(req!.range, req!.group_by); return { report: state === 'vacio' ? { ...report, rows: [], budgets: [] } : report }; }
    case 'get_approval_stats': return { days: approvalDays };
    case 'list_channel_pages': return { pages: pages.map(({ markdown: _, ...page }) => page) };
    case 'get_channel_page': {
      const page = pages.find((page) => page.id === (req!.page_id ?? req!.id));
      if (page?.id === 'winter') {
        const version = calls.filter((call) => call.type === 'get_channel_page').length;
        return { page: { ...page, version, markdown: campaignVersions[version - 1] } };
      }
      return { page };
    }
    case 'get_task_goal': return { goal: null };
    case 'task_timeline': case 'bot_timeline': return { entries: [] };
    case 'list_plugins': return { plugins: [] };
    case 'list_drafts': return { drafts: [] };
    default: return {};
  }
});

const { store } = await import('../../src/lib/store.svelte');
const { languagePreference } = await import('../../src/lib/i18n');
store.connection = { state: state === 'corte' ? 'disconnected' : 'connected', socket: '', capabilities: ['set_routine_enabled', 'routine_expected_version'] } as never;
store.notify.enabled = false;
store.bots = bots as never;
store.channels = bots.map((bot) => ({ id: bot.channel_id, name: bot.is_front ? 'general' : bot.name, bot_id: bot.id })) as never;
store.questions = questions as never;
store.openBot = async () => {};
if (view === 'inbox' && (!state || state === 'parada')) { store.attention = pendingAttention; store.attentionLoad = { kind: 'ready' }; }
if (state === 'vacio') { pendingAttention = []; }
store.taskLoadState = state === 'carga' ? 'loading' : state === 'error' ? 'error' : 'ready';
store.tasks = state ? [] : tasks;
if (!state) for (const id of Object.keys(dispatches)) await store.loadTaskDispatches(id);

const root = () => document.getElementById('app')!;
const load: Record<string, () => Promise<unknown>> = {
  inbox: async () => mount((await import('../../src/lib/InboxView.svelte')).default, { target: root(), props: { compact: params.has('compact') } }),
  tasks: async () => {
    const taskId = params.get('task');
    store.view = { kind: 'tasks', taskId: taskId ?? undefined } as never;
    mount((await import('../../src/lib/TasksView.svelte')).default, { target: root(), props: {
      get taskId() { return store.view.kind === 'tasks' ? store.view.taskId ?? null : null; },
      get botId() { return store.view.kind === 'tasks' ? store.view.botId ?? null : null; },
    } });
  },
  routines: async () => mount((await import('../../src/lib/RoutinesView.svelte')).default, { target: root() }),
  usage: async () => mount((await import('../../src/lib/UsageView.svelte')).default, { target: root() }),
  approvals: async () => { root().style.padding = '24px'; mount((await import('../../src/lib/ApprovalStats.svelte')).default, { target: root() }); },
  work: async () => { root().style.overflow = 'auto'; mount((await import('../../src/lib/WorkInboxView.svelte')).default, { target: root() }); },
  minutes: async () => mount((await import('../../src/lib/MinutesReview.svelte')).default, { target: root() }),
  pages: async () => { root().style.display = 'flex'; mount((await import('../../src/lib/ChannelPages.svelte')).default, { target: root(), props: { channelId: 'general' } }); },
};
await load[view]();
await tick();
Object.assign(window, { __work: {
  store, calls, languagePreference,
  setTask: (id: string, patch: Partial<Task>) => { store.tasks = store.tasks.map((t) => (t.id === id ? { ...t, ...patch } : t)); },
  ready: true,
} });
