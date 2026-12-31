/** App real con un puente Tauri ficticio para recorrer Ajustes → equipo (#760). Sin red ni cuota. */
import '@fontsource/nunito/latin-600.css';
import '@fontsource/nunito/latin-700.css';
import '@fontsource/nunito/latin-800.css';
import '@fontsource/nunito/latin-900.css';
import '../src/startup.css';
import { mount } from 'svelte';
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import App from '../src/App.svelte';
import { store } from '../src/lib/store.svelte';
import { createGalleryConnection } from './team-gallery-connection';
import { openGalleryBots } from './team-gallery-bots';
import { version as appVersion } from '../package.json';

const query = new URLSearchParams(location.search);
/** `bots`: Ajustes → Bots y permisos; `team`: la guía del equipo dentro de Ajustes. */
const screen = query.get('screen') ?? 'bots';
/** `solo`, `equipo`, `cargando`, `sin-conexion`, `corte`, `fallo-alta`, `respuesta-perdida` o `recarga-antigua`. */
const state = query.get('state') ?? 'solo';
/** Modo global (`auto` o `ask`) y excepción de los bots existentes (`ask`, `auto` o `error`). */
const globalMode = query.get('global') === 'ask' ? 'ask' : 'auto';
const botMode = query.get('bot');
const now = Date.now();

const mascot = (color: string, kind = 'gota') => ({ kind, material: 'mixto', eyes: 'pastillas', gaze: 'frente', color });
const coordi = {
  // `principal=writer` o `nombre=Redactor`: el principal coincide por plantilla o por nombre con
  // una propuesta (aparece en su tarjeta).
  id: 'bot-coordi', name: query.get('nombre') ?? 'Coordi', template: query.get('principal') ?? 'coordinator', is_front: true, engine: 'default',
  mascot_seed: 21, created_at_ms: now - 86_400_000, channel_id: 'canal-coordi',
  capabilities: ['coordination'], mascot: mascot('#7aa2f7'),
};
const teammates = [
  { id: 'bot-redactor', name: 'Redactor', template: 'writer', state: 'idle', color: '#9ece6a', kind: 'nube' },
  { id: 'bot-investigador', name: 'Investigador', template: 'researcher', state: 'working', color: '#bb9af7', kind: 'gota' },
  { id: 'bot-programador', name: 'Programador', template: 'developer', state: 'waiting_approval', color: '#e0af68', kind: 'cubo' },
].map(({ state: botState, color, kind, ...bot }, i) => ({
  bot: {
    ...bot, is_front: false, engine: 'default', mascot_seed: 30 + i, created_at_ms: now - 3_600_000,
    channel_id: `canal-${bot.id}`, capabilities: bot.template === 'developer' ? ['dev'] : ['memory'], mascot: mascot(color, kind),
  },
  state: botState,
}));

/** `recarga-antigua`: el equipo completo y, al reconectar, la observación 672 de #780. */
const withTeam = state === 'equipo' || state === 'recarga-antigua';
let bots = withTeam ? [coordi, ...teammates.map(({ bot }) => bot)] : [coordi];
const initialBots = [...bots];
const states = new Map<string, string>(withTeam ? teammates.map(({ bot, state: s }) => [bot.id, s]) : []);
const templates = [
  ['assistant', 'Asistente', 'Te ayuda con encargos generales y preguntas del día a día.', ['memory']],
  ['writer', 'Redactor', 'Escribe y revisa textos, correos y documentos.', ['memory']],
  ['researcher', 'Investigador', 'Busca, compara fuentes y resume lo que encuentra.', ['memory']],
  ['developer', 'Programador', 'Trabaja en el código y propone cambios para revisión.', ['dev']],
  ['dr-cascaron', 'Dr. Cascarón', 'Diseña y mejora asistentes a partir de casos concretos', []],
].map(([id, name, blurb, capabilities], i) => ({
  id, name, blurb, group: id === 'dr-cascaron' ? 'team' : 'assistant', soul: '', instructions: '', capabilities,
  mascot: id === 'dr-cascaron'
    ? { kind: 'alubia', material: 'mixto', eyes: 'rendija', gaze: 'lado', color: '#FFCE63' }
    : mascot(['#7dcfff', '#9ece6a', '#bb9af7', '#e0af68'][i]),
}));
const created: string[] = [];
const connectionEvents: string[] = [];
let holdNextListBots = false;
let failNextListBots = false;
let releaseHeldListBots: (() => void) | undefined;
let heldReload: Promise<void> | undefined;
function holdNextReload() {
  holdNextListBots = true;
  const reload = store.reload;
  store.reload = function () {
    store.reload = reload;
    heldReload = reload.call(store);
    return heldReload;
  };
}

async function finishHeldReload() {
  if (!releaseHeldListBots || !heldReload) throw new Error('No hay recarga retenida');
  releaseHeldListBots();
  releaseHeldListBots = undefined;
  await heldReload;
  heldReload = undefined;
}
const connection = createGalleryConnection(state !== 'sin-conexion', state === 'corte', async (event) => {
  connectionEvents.push(event.state);
  await emit('omabot:connection', event);
});

function emptyReply() {
  return {
    tasks: [], items: [], unread: [], snoozes: [], plugins: [], questions: [], templates: [], groups: [],
    review_rules: [], proposals: [], grants: [], suggestions: [], queue: [], briefs: [], messages: [],
    active_replies: [], skills: [], routines: [], entries: [], reactions: [],
  };
}

async function reply(req: Record<string, unknown>) {
  if (req.type === 'list_engines') {
    return {
      // IA real del catálogo con datos ficticios: el puente está simulado y nada sale de aquí.
      engines: [
        { id: 'claude', display_name: 'Claude Code', kind: 'cli', available: true, status: { state: 'ready' }, models: [], has_api_key: false, needs_api_key: false },
        { id: 'codex', display_name: 'Codex', kind: 'cli', available: true, status: { state: 'ready' }, models: [], has_api_key: false, needs_api_key: false },
      ],
      default_engine: 'claude', checked_at_ms: now,
    };
  }
  if (req.type === 'list_templates') return { ...emptyReply(), templates };
  if (req.type === 'get_permission_mode') {
    if (!req.bot_id) return { global: globalMode, effective: globalMode };
    if (botMode === 'error') throw new Error('Lectura ficticia de permisos fallida');
    return botMode === 'ask' || botMode === 'auto'
      ? { global: globalMode, override_mode: botMode, effective: botMode }
      : { global: globalMode, effective: globalMode };
  }
  if (req.type === 'create_bot') {
    if (state === 'fallo-alta') throw new Error('Guardado ficticio fallido');
    const bot = {
      id: `bot-${String(req.template)}`, name: String(req.name), template: req.template, is_front: req.is_front === true,
      engine: String(req.engine ?? 'default'), mascot_seed: 40 + created.length, created_at_ms: now,
      capabilities: req.capabilities, mascot: req.mascot,
      ...(req.soul ? { soul: req.soul } : {}), ...(req.instructions ? { instructions: req.instructions } : {}),
      ...(req.workdir ? { workdir: req.workdir } : {}), personal_config: req.personal_config === true,
      ...(req.model ? { model: req.model } : {}), ...(req.effort ? { effort: req.effort } : {}),
    };
    created.push(bot.id);
    bots = [...bots, bot as typeof coordi];
    if (state !== 'sin-evento') await emit('omabot:event', { type: 'bot_created', bot });
    if (state === 'baja-antes-del-acuse') {
      bots = bots.filter((current) => current.id !== bot.id);
      await emit('omabot:event', { type: 'bot_deleted', bot_id: bot.id });
    } else if (state === 'cambio-antes-del-acuse') {
      const updated = { ...bot, engine: 'codex', capabilities: ['dev'] } as typeof coordi;
      bots = bots.map((current) => current.id === bot.id ? updated : current);
      await emit('omabot:event', { type: 'bot_updated', bot: updated });
    }
    failNextListBots = query.has('failAfterCreate');
    if (await connection.cutAfterCreate()) {
      if (query.get('duringCut') === 'update') {
        bots = bots.map((current) => current.id === bot.id
          ? { ...current, engine: 'codex', capabilities: ['dev'] } : current);
      }
      throw new Error('Conexión ficticia cortada tras guardar');
    }
    if (state === 'respuesta-perdida') throw new Error('Acuse ficticio perdido tras guardar');
    return { bot };
  }
  return emptyReply();
}

mockWindows('main');
mockIPC((command, args) => {
  if (command === 'visibility') return true;
  if (command === 'connection') {
    return !connection.connected
      ? { state: 'disconnected', socket: 'simulado', error: 'Conexión ficticia cerrada', retry_in_ms: 3000 }
      : { state: 'connected', socket: 'simulado' };
  }
  if (command === 'status') {
    if (state === 'cargando') return new Promise(() => {});
    return {
      type: 'status', daemon_version: appVersion, protocol_version: 1, uptime_ms: 60_000,
      bots: bots.length, channels: 1, default_engine: 'claude',
    };
  }
  if (command === 'list_bots') {
    if (failNextListBots) {
      failNextListBots = false;
      throw new Error('Lectura ficticia fallida tras el alta');
    }
    if (!connection.connected) throw new Error('Conexión ficticia cerrada');
    if (holdNextListBots) {
      // El daemon contesta con lo que tiene ahora, pero la respuesta llega cuando la suelta la prueba.
      holdNextListBots = false;
      const snapshot = [...bots];
      return new Promise((resolve) => { releaseHeldListBots = () => resolve(snapshot); });
    }
    return bots;
  }
  if (command === 'list_channels') return [];
  if (command === 'bot_states') return bots.map(({ id }) => ({ bot_id: id, state: states.get(id) ?? 'idle' }));
  if (command === 'list_messages') return [];
  if (command === 'request') return reply((args?.req ?? {}) as Record<string, unknown>);
  return undefined;
}, { shouldMockEvents: true });

Object.assign(window, {
  __gallery: {
    created,
    connectionEvents,
    isConnected: () => connection.connected,
    botIds: () => bots.map(({ id }) => id),
    storeBotIds: () => store.bots.map(({ id }) => id),
    storeBot: (id: string) => store.bots.find((bot) => bot.id === id) ?? null,
    reconnect: () => connection.reconnect(),
    disconnect: () => connection.disconnect(),
    /** Retiene la próxima `list_bots` (al reconectar, la de la recarga global del store). */
    holdNextListBots: holdNextReload,
    hasHeldListBots: () => !!releaseHeldListBots,
    releaseHeldListBots: finishHeldReload,
    /** Simula una recarga global antigua que termina después de confirmar el alta. */
    applyDelayedStaleList: () => { store.bots = [...initialBots]; },
    openTeam: () => { store.view = { kind: 'team' }; },
    /** La lista del daemon queda actualizada; la UI la verá al volver a comprobar. */
    removeFromServer: (botId: string) => { bots = bots.filter(({ id }) => id !== botId); },
    deleteFromServerAndEmit: async (botId: string) => {
      bots = bots.filter(({ id }) => id !== botId);
      await emit('omabot:event', { type: 'bot_deleted', bot_id: botId });
    },
    updateFromServer: (botId: string, patch: Record<string, unknown>) => {
      bots = bots.map((bot) => bot.id === botId ? { ...bot, ...patch } : bot);
    },
    updateFromServerAndEmit: async (botId: string, patch: Record<string, unknown>) => {
      bots = bots.map((bot) => bot.id === botId ? { ...bot, ...patch } : bot);
      const bot = bots.find(({ id }) => id === botId);
      if (bot) await emit('omabot:event', { type: 'bot_updated', bot });
    },
    /** Alta hecha fuera de la guía (otro cliente o Coordi): llega solo por evento. */
    createFromServerAndEmit: async (bot: Record<string, unknown>) => {
      const full = { ...coordi, is_front: false, capabilities: ['memory'], ...bot } as typeof coordi;
      bots = [...bots, full];
      await emit('omabot:event', { type: 'bot_created', bot: full });
    },
    /** Cambia el estado de un bot como lo haría el daemon. */
    setState: (botId: string, botState: string) => emit('omabot:event', { type: 'bot_state_changed', bot_id: botId, state: botState }),
    view: () => store.view,
  },
});

store.view = screen === 'team' ? { kind: 'team' } as typeof store.view : { kind: 'settings' };
const target = document.querySelector<HTMLElement>('#app');
if (!target) throw new Error('Falta el contenedor de la galería');
mount(App, { target });

// La galería abre la sección como la persona; los estados de fallo prueban solos la acción principal.
if (screen === 'bots') {
  openGalleryBots(target);
} else {
  const autoAdd = state === 'corte' || state === 'fallo-alta' || state === 'respuesta-perdida';
  // Ajustes se carga aparte y, con Vite en frío y otras pruebas en paralelo, la guía puede tardar
  // más de 5 s en montarse. La espera previa tiene su propio tope; los 5 s cuentan desde el
  // montaje o el clic. Si algo vence, se deja el motivo en `galleryTimeout` y no se marca lista.
  const mountDeadline = Date.now() + 30_000;
  const timeout = (reason: string) => { document.documentElement.dataset.galleryTimeout = reason; };
  if (!autoAdd) {
    let deadline: number | undefined;
    const waitForTeam = () => {
      const mounted = !!document.querySelector('#team-guide-title') && !!document.querySelector('footer button');
      const settled = !document.querySelector('fieldset')?.hasAttribute('disabled') || !connection.connected;
      if (mounted) deadline ??= Date.now() + 5000;
      if (mounted && settled) {
        if (state === 'recarga-antigua') void staleReloadAfterReconnect();
        else document.documentElement.dataset.galleryReady = 'true';
      } else if (deadline !== undefined && Date.now() >= deadline) {
        // Solo `cargando` se queda cargando a propósito: ahí la carga es el estado que se captura.
        if (state === 'cargando') document.documentElement.dataset.galleryReady = 'true';
        else timeout('fichas');
      } else if (deadline === undefined && Date.now() >= mountDeadline) timeout('montaje');
      else setTimeout(waitForTeam, 20);
    };
    waitForTeam();
  } else {
    const addAndWait = () => {
      const button = document.querySelector<HTMLButtonElement>('.card button.primary');
      if (button && !button.disabled) {
        button.click();
        const deadline = Date.now() + 5000;
        const waitForResult = () => {
          const currentButton = document.querySelector<HTMLButtonElement>('.card button.primary');
          if (state === 'corte' && !connection.connected) {
            void connection.reconnect().then(waitForConnection);
          } else if (document.querySelector('[role="status"]') && (!currentButton || !currentButton.disabled)) {
            document.documentElement.dataset.galleryReady = 'true';
          } else if (Date.now() < deadline) setTimeout(waitForResult, 20);
          else timeout('alta');
        };
        waitForResult();
      } else if (Date.now() < mountDeadline) setTimeout(addAndWait, 20);
      else timeout('montaje');
    };
    addAndWait();
  }
}

/** Reconecta con la recarga global retenida; mientras, Redactor se retira, Investigador pasa a
 * Codex y otro cliente da de alta a Asistente. Después llega la recarga con la lista antigua. */
async function staleReloadAfterReconnect() {
  const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  holdNextReload();
  await connection.disconnect();
  await connection.reconnect();
  const deadline = Date.now() + 5000;
  const settled = () => {
    const check = [...document.querySelectorAll<HTMLButtonElement>('footer button')]
      .find((button) => button.textContent?.trim() === 'Volver a comprobar');
    return !!releaseHeldListBots && !!check && !check.disabled && !document.querySelector('fieldset')?.disabled;
  };
  while (!settled() && Date.now() < deadline) await wait(20);
  bots = bots.filter(({ id }) => id !== 'bot-redactor');
  await emit('omabot:event', { type: 'bot_deleted', bot_id: 'bot-redactor' });
  bots = bots.map((bot) => bot.id === 'bot-investigador' ? { ...bot, engine: 'codex' } : bot);
  await emit('omabot:event', { type: 'bot_updated', bot: bots.find(({ id }) => id === 'bot-investigador') });
  const assistant = { ...coordi, id: 'bot-asistente-externo', name: 'Asistente', template: 'assistant', is_front: false, engine: 'codex', capabilities: ['memory'] };
  bots = [...bots, assistant];
  await emit('omabot:event', { type: 'bot_created', bot: assistant });
  await finishHeldReload();
  // La captura enseña Redactor (la baja) e Investigador (el cambio de IA).
  [...document.querySelectorAll<HTMLElement>('.card')]
    .find((card) => card.querySelector('h3')?.textContent === 'Redactor')
    ?.scrollIntoView({ block: 'start' });
  document.documentElement.dataset.galleryReady = 'true';
}

function waitForConnection() {
  const deadline = Date.now() + 5000;
  const check = () => {
    const notice = document.querySelector('[role="status"]')?.textContent ?? '';
    const recovered = notice.includes('ya está en tu equipo') && document.body.innerText.includes('Siguiente paso:');
    if (store.connected && recovered) document.documentElement.dataset.galleryReady = 'true';
    else if (Date.now() < deadline) setTimeout(check, 20);
  };
  check();
}
