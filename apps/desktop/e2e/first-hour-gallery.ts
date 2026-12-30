/** App real con una respuesta Tauri ficticia, seleccionada por la URL. */
import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '@fontsource/jetbrains-mono/latin-500.css';
import '@fontsource/jetbrains-mono/latin-700.css';
import '../src/startup.css';
import { mount } from 'svelte';
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import App from '../src/App.svelte';
import { store } from '../src/lib/store.svelte';
import type { Task } from '../src/lib/types';
import { twoReports } from './two-reports';
import { version as appVersion } from '../package.json';

const query = new URLSearchParams(location.search);
const screen = query.get('screen') ?? 'tasks';
const state = query.get('state') ?? 'data';
const now = Date.now();
const botId = 'bot-ficticio';
const channelId = 'canal-ficticio';
// «dos-encargos»: Faro y Nube terminan a la vez (ver `two-reports.ts`).
const pair = state === 'dos-encargos' ? twoReports(query, botId) : null;
const welcomeStep = ['welcome-engine', 'welcome-key', 'welcome-mascot'].includes(screen);

const bot = {
  id: botId,
  name: 'Coordi',
  template: 'coordinator',
  is_front: true,
  engine: welcomeStep ? 'default' : 'fake',
  mascot_seed: 21,
  created_at_ms: now - 86_400_000,
  channel_id: channelId,
  capabilities: ['coordination', 'dev'],
  mascot: { kind: 'gota', material: 'mixto', color: '#7aa2f7', eyes: 'pastillas' },
};
const channel = {
  id: channelId,
  name: 'general',
  created_at_ms: now - 86_400_000,
  bot_id: botId,
  members: [botId],
};

// Lo que elegiría la persona en cada caso: la IA propuesta si hay alguna lista (Claude Code)
// y, si no, la IA de API, que es la única que puede preparar sin salir de omaBOT.
const selectedEngine = ['una-lista', 'varias-listas'].includes(state) ? 'claude' : 'openai';

const statusById = new Map<string, string>([
  ['claude', state === 'nada-instalado' ? 'not_installed' : state === 'falta-sesion' ? 'needs_login' : 'ready'],
  ['codex', state === 'varias-listas' ? 'ready' : state === 'una-lista' ? 'needs_login' : 'not_installed'],
  ['grok', state === 'varias-listas' ? 'needs_login' : 'not_installed'],
]);

function engineEntries() {
  const clis = [
    ['claude', 'Claude Code'],
    ['codex', 'Codex'],
    ['grok', 'Grok'],
  ].map(([id, display_name]) => {
    const status = statusById.get(id) ?? 'not_installed';
    return {
      id, display_name, kind: 'cli', available: status !== 'not_installed',
      status: { state: status }, personal_session_only: ['ready', 'needs_login'].includes(status),
      models: [], has_api_key: false, needs_api_key: false,
      ...(status === 'not_installed'
        ? { install: { action: 'install', method: 'npm', command: `printf 'Instalación ficticia de ${display_name}'` } }
        : {}),
    };
  });
  // Motor real de API (OpenAI) con datos ficticios: sin clave, sin modelos y sin red. El
  // puente está simulado, así que nada sale hacia el proveedor. En el paso 3 se finge que la
  // clave ya se guardó para enseñar la mascota.
  const providerReady = screen === 'welcome-mascot' && selectedEngine === 'openai';
  return [
    ...clis,
    {
      id: 'openai', display_name: 'OpenAI', kind: 'api', available: true,
      status: { state: providerReady ? 'ready' : 'needs_api_key' }, models: [],
      default_base_url: 'https://api.openai.com/v1',
      has_api_key: providerReady, needs_api_key: true,
    },
  ];
}

let tasks: Task[] = state === 'data' ? [
  {
    id: 'tarea-ficticia',
    title: 'Mostrar el resultado del primer encargo',
    description: 'Comprobar el flujo de bienvenida con datos de prueba.',
    state: 'in_progress',
    assigned_bot_id: botId,
    created_at_ms: now - 2_400_000,
    updated_at_ms: now - 30_000,
    note: { text: 'Estoy revisando el resultado y preparando el resumen.', bot_id: botId, at_ms: now - 30_000 },
  },
  {
    id: 'tarea-ficticia-pr',
    title: 'Validar que el PR muestre su resultado',
    state: 'awaiting_merge',
    assigned_bot_id: botId,
    repo: 'equipo/app-ficticia',
    pr_number: 42,
    created_at_ms: now - 4_800_000,
    updated_at_ms: now - 600_000,
  },
] : [];

// Estado controlado para auditar el primer encargo: lista vacía, lectura lenta, error, reintento
// y tarea creada mientras no hay conexión. No requiere daemon ni repositorio.
let taskListMode: 'ready' | 'slow' | 'fail' = 'ready';
const taskListWaiters: Array<() => void> = [];
let sendCount = 0;

// «en-vivo»: el tablero empieza vacío y `__gallery.step()` emite, uno a uno, los eventos
// `task_*` y `bot_state_changed` del primer encargo, como los mandaría el daemon.
const live = state === 'en-vivo';
const forja = {
  id: 'bot-forja', name: 'Forja', template: 'developer', is_front: false, engine: 'fake',
  mascot_seed: 7, created_at_ms: now - 86_400_000, channel_id: 'canal-forja', capabilities: ['dev'],
};
const liveTask: Task = {
  id: 'tarea-viva', title: 'Añadir el modo oscuro a la página de ayuda', state: 'pending',
  repo: 'equipo/app-ficticia', issue_number: 12, created_at_ms: now - 60_000, updated_at_ms: now - 60_000,
};
const liveSteps: { event: 'task_created' | 'task_updated'; task: Partial<Task>; bot?: string }[] = [
  { event: 'task_created', task: {} },
  {
    event: 'task_updated', bot: 'working',
    task: {
      state: 'in_progress', assigned_bot_id: forja.id, branch: 'bot/tarea-viva-modo-oscuro',
      note: { text: 'Leyendo la issue y preparando el cambio.', bot_id: forja.id, at_ms: now },
    },
  },
  {
    event: 'task_updated', bot: 'idle',
    task: {
      state: 'pr_open', pr_number: 7, head_sha: 'abc1234',
      note: { text: 'Controles en verde; PR abierto para revisión.', bot_id: forja.id, at_ms: now },
    },
  },
  { event: 'task_updated', task: { state: 'awaiting_merge' } },
  { event: 'task_updated', task: { state: 'merged', note: undefined } },
];
// `previas=N`: N tareas terminadas más recientes que la seguida, que ya está en la lista al
// abrir. Al terminar, la seguida queda detrás de ellas en «Terminadas».
const previous = live ? Math.max(0, Number(query.get('previas') ?? 0) || 0) : 0;
const previousTasks: Task[] = Array.from({ length: previous }, (_, i) => ({
  id: `terminada-${i + 1}`, title: `Tarea terminada ficticia ${i + 1}`, state: 'merged',
  assigned_bot_id: botId, created_at_ms: now - 7_200_000, updated_at_ms: now - 1_000 * (i + 1),
}));
if (previous) tasks.push(...previousTasks, { ...liveTask, updated_at_ms: now - 3_600_000 });
let liveStep = -1;
let listTasksCalls = 0;
const resumeChecks: string[] = [];
let current = liveTask;
const gallery = {
  get listTasksCalls() { return listTasksCalls; },
  get resumeChecks() { return resumeChecks; },
  showFailedTasks() {
    store.openTasks();
    store.tasks = Array.from({ length: 22 }, (_, i) => ({
      id: `fallida-${i}`, title: `Tarea fallida ${i}`, state: 'failed' as const,
      created_at_ms: now, updated_at_ms: now, ...(i === 21 ? { pr_number: 50, worktree_path: '/ficticio' } : {}),
    }));
  },
  showFinishedTasks() {
    store.openTasks();
    store.tasks = Array.from({ length: 22 }, (_, i) => ({
      id: `terminada-prueba-${i}`, title: `Tarea terminada ${i}`, state: 'merged' as const,
      created_at_ms: now, updated_at_ms: now,
    }));
  },
  get taskListWaiting() { return taskListWaiters.length; },
  get sendCount() { return sendCount; },
  setTaskListMode(mode: 'ready' | 'slow' | 'fail') { taskListMode = mode; },
  releaseTaskList(which: 'first' | 'last' = 'first') {
    const [release] = taskListWaiters.splice(which === 'last' ? -1 : 0, 1);
    release?.();
  },
  addFirstTask() {
    tasks = [{
      id: 'tarea-primer-encargo', title: 'Preparar el primer resumen', state: 'in_progress',
      assigned_bot_id: botId, created_at_ms: now, updated_at_ms: now,
    }];
  },
  async disconnect() { await emit('omabot:connection', { state: 'disconnected', socket: 'simulado' }); },
  async reconnect() { await emit('omabot:connection', { state: 'connected', socket: 'simulado' }); },
  get step() { return liveStep; },
  /** Emite el siguiente evento; devuelve el estado de la tarea o `null` si no quedan pasos. */
  async next() {
    const next = liveSteps[liveStep + 1];
    if (!next) return null;
    liveStep += 1;
    current = { ...current, ...next.task, updated_at_ms: now + liveStep * 60_000 };
    if (next.bot) await emit('omabot:event', { type: 'bot_state_changed', bot_id: forja.id, state: next.bot });
    await emit('omabot:event', { type: next.event, task: current });
    return current.state;
  },
  /** Entrega un informe ficticio sin PR para recorrer «Entregadas» en Tareas. */
  async deliver() {
    await emit('omabot:event', { type: 'dispatch_updated', dispatch: {
      id: 'intento-tarea-viva', task_id: liveTask.id, bot_id: forja.id,
      attempt: 1, kind: 'work', state: 'done', summary: 'Cambio ficticio terminado.',
      started_at_ms: now - 60_000, ended_at_ms: now,
    } });
    return 'done';
  },
  clearSelection() {
    store.openTasks();
  },
  selectTask() {
    store.openTasks({ taskId: liveTask.id });
  },
  twoReports: pair?.api ?? null,
};
Object.assign(window, { __gallery: gallery });

function emptyReply() {
  return {
    tasks: [], items: [], unread: [], snoozes: [], plugins: [], questions: [],
    templates: [], groups: [], review_rules: [], proposals: [], grants: [],
    suggestions: [], queue: [], briefs: [], messages: [], active_replies: [],
    skills: [], routines: [], entries: [], reactions: [],
  };
}

async function reply(req: Record<string, unknown>) {
  if (state === 'loading') return new Promise(() => {});
  if (state === 'error') throw new Error('Error ficticio del puente Tauri');
  if (req.type === 'check_task_resume' && typeof req.task_id === 'string') resumeChecks.push(req.task_id);
  const paired = pair?.reply(req);
  if (paired) return { ...emptyReply(), ...paired };
  if (req.type === 'list_engines') {
    return {
      engines: engineEntries(),
      default_engine: 'claude',
      checked_at_ms: now,
    };
  }
  if (req.type === 'list_tasks') {
    listTasksCalls += 1;
    const listedTasks = live && liveStep >= 0
      ? [...tasks.filter((task) => task.id !== current.id), current]
      : [...tasks];
    if (taskListMode === 'slow') {
      await new Promise<void>((resolve) => { taskListWaiters.push(resolve); });
    } else if (taskListMode === 'fail') {
      taskListMode = 'ready';
      throw new Error('Error ficticio al leer la lista de tareas');
    }
    return { ...emptyReply(), tasks: listedTasks };
  }
  if (live && req.type === 'merge_readiness' && current.pr_number) {
    return { readiness: { task_id: current.id, pr_number: current.pr_number, head_sha: current.head_sha, ci: 'success' } };
  }
  return emptyReply();
}

mockWindows('main');
mockIPC((command, args) => {
  if (command === 'visibility') return true;
  if (command === 'connection') return { state: 'connected', socket: 'simulado' };
  if (command === 'status') return {
    type: 'status', daemon_version: appVersion, protocol_version: 1,
    uptime_ms: 60_000, bots: 1, channels: 1, default_engine: 'fake',
    ...(welcomeStep ? { onboarding_bot_id: botId } : {}),
  };
  if (command === 'list_bots') return live ? [bot, forja] : pair ? [bot, ...pair.bots] : [bot];
  if (command === 'list_channels') return pair ? [channel, ...pair.channels] : [channel];
  if (command === 'bot_states') {
    return [{ bot_id: botId, state: 'idle' }, ...(live ? [{ bot_id: forja.id, state: 'idle' }] : []),
      ...(pair?.botStates() ?? [])];
  }
  if (command === 'list_messages') return [];
  if (command === 'send_message') {
    sendCount += 1;
    const { channel } = args as { channel: string };
    return { channel_id: channel, bot_id: botId, reply_id: 'turno-ficticio', delivery: 'queued' };
  }
  if (command === 'request') return reply((args?.req ?? {}) as Record<string, unknown>);
  return undefined;
}, { shouldMockEvents: true });

const screenViews = {
  'welcome-engine': { kind: 'chat' },
  'welcome-key': { kind: 'chat' },
  'welcome-mascot': { kind: 'chat' },
  chat: { kind: 'chat' },
  tasks: { kind: 'tasks', taskId: state === 'data' ? 'tarea-ficticia' : live ? liveTask.id : null },
  inbox: { kind: 'inbox' },
  routines: { kind: 'routines' },
  settings: { kind: 'settings' },
  team: { kind: 'team-onboarding' },
  agent: { kind: 'agent', botId },
  channel: { kind: 'channel', channelId },
} as const;

if (welcomeStep) {
  // Paso 2: IA elegida, acceso sin confirmar. Paso 3: además, acceso confirmado con «Siguiente».
  const guide = screen === 'welcome-key' ? { engine: selectedEngine, progress: 'engine' }
    : screen === 'welcome-mascot' ? { engine: selectedEngine, access: selectedEngine, progress: 'engine' }
    : undefined;
  if (guide) localStorage.setItem(`omabot.onboarding.${botId}`, JSON.stringify(guide));
  else localStorage.removeItem(`omabot.onboarding.${botId}`);
}
store.view = screenViews[screen as keyof typeof screenViews] ?? screenViews.tasks;
const target = document.querySelector<HTMLElement>('#app');
if (!target) throw new Error('Falta el contenedor de la galería');
mount(App, { target });
document.documentElement.dataset.galleryScreen = screen;
document.documentElement.dataset.galleryState = state;
document.documentElement.dataset.galleryReady = 'true';
