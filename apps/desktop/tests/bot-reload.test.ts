// Recarga global de bots al reconectar (#760): el store real con un puente Tauri ficticio, sin
// daemon. La lectura de `list_bots` se retiene para que eventos y cortes lleguen mientras tanto.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import test from 'node:test';
import type { ViteDevServer } from 'vite';
import { createServer } from './vite-server.ts';

type Json = Record<string, any>;

const bot = (id: string, name: string, extra: Json = {}) => ({
  id, name, is_front: id === 'bot-coordi', engine: 'claude', mascot_seed: 1, created_at_ms: 1,
  channel_id: `canal-${id}`, template: 'writer', capabilities: ['memory'], ...extra,
});
const channel = (id: string, name: string) => ({ id, name, kind: 'dm', created_at_ms: 1, members: [], ...(id.startsWith('canal-bot-') ? { bot_id: id.slice(6) } : {}) });

/** Daemon ficticio: lo que contesta, qué lecturas de bots retiene y los oyentes de eventos. */
function fakeBridge() {
  const server = {
    bots: [bot('bot-coordi', 'Coordi'), bot('bot-redactor', 'Redactor'), bot('bot-investigador', 'Investigador')],
    channels: [channel('general', 'general'), channel('canal-bot-redactor', 'redactor'), channel('canal-bot-investigador', 'investigador')],
    questions: [] as Json[],
    grants: [] as Json[],
  };
  const held: { resolve: (bots: Json[]) => void; snapshot: Json[] }[] = [];
  let hold = 0;
  let listBotsCalls = 0;
  const callbacks = new Map<number, (e: Json) => void>();
  const listeners = new Map<string, number[]>();
  let nextId = 1;
  const invoke = async (cmd: string, args: Json = {}) => {
    switch (cmd) {
      case 'plugin:event|listen': {
        (listeners.get(args.event) ?? listeners.set(args.event, []).get(args.event)!).push(args.handler);
        return args.handler;
      }
      case 'plugin:event|unlisten': return undefined;
      case 'visibility': return true;
      case 'connection': return { state: 'disconnected', socket: 'simulado' };
      case 'status': return { type: 'status', daemon_version: 'prueba', protocol_version: 1, uptime_ms: 1, bots: server.bots.length, channels: 1, default_engine: 'claude' };
      case 'list_bots': {
        listBotsCalls++;
        // El daemon lee ahora; la respuesta llega cuando la prueba la suelta.
        const snapshot = structuredClone(server.bots);
        if (hold > 0) {
          hold--;
          return new Promise((resolve) => held.push({ resolve, snapshot }));
        }
        return snapshot;
      }
      case 'list_channels': return structuredClone(server.channels);
      case 'bot_states': return server.bots.map(({ id }) => ({ bot_id: id, state: 'idle' }));
      case 'take_link': return null;
      case 'request': {
        const req = args.req as Json;
        if (req.type === 'list_questions') return { questions: structuredClone(server.questions) };
        if (req.type === 'list_grants') return { grants: structuredClone(server.grants) };
        return {
          tasks: [], items: [], unread: [], snoozes: [], plugins: [], questions: [], templates: [], groups: [],
          proposals: [], grants: [], suggestions: [], queue: [], briefs: [], messages: [], active_replies: [],
          skills: [], routines: [], entries: [], reactions: [], dispatches: [], engines: [], default_engine: 'claude',
          checked_at_ms: 1, gateways: [],
        };
      }
      default: return [];
    }
  };
  const emit = (event: string, payload: unknown) => {
    for (const id of listeners.get(event) ?? []) callbacks.get(id)?.({ event, id: 0, payload });
  };
  const globals = globalThis as Json;
  globals.window = {
    __TAURI_INTERNALS__: {
      invoke,
      transformCallback: (cb: (e: Json) => void) => { const id = nextId++; callbacks.set(id, cb); return id; },
      unregisterCallback: (id: number) => callbacks.delete(id),
    },
    __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    addEventListener: () => {},
    location: { search: '' },
  };
  globals.document ??= {
    addEventListener: () => {}, visibilityState: 'visible', hasFocus: () => false,
    documentElement: { classList: { toggle: () => {}, add: () => {}, remove: () => {} }, dataset: {}, style: {} },
  };
  return {
    server,
    holdListBots: (n = 1) => { hold += n; },
    held,
    listBotsCalls: () => listBotsCalls,
    event: (payload: Json) => emit('omabot:event', payload),
    connect: () => emit('omabot:connection', { state: 'connected', socket: 'simulado', capabilities: ['bot_update_checked', 'bot_update_composite'] }),
    disconnect: () => emit('omabot:connection', { state: 'disconnected', socket: 'simulado', error: 'Corte ficticio', retry_in_ms: 1 }),
  };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 30));
async function until(check: () => boolean, what: string) {
  const deadline = Date.now() + 3000;
  while (!check()) {
    if (Date.now() > deadline) throw new Error(`No llegó: ${what}`);
    await settle();
  }
}

/** Para ver el «antes» sin tocar ficheros: `BOT_RELOAD_STORE_REF=<commit>` carga el store de ese
 * commit (p. ej., `BOT_RELOAD_STORE_REF=main node --test tests/bot-reload.test.ts`). */
function storeAtRef() {
  const ref = process.env.BOT_RELOAD_STORE_REF;
  return {
    name: 'store-at-ref',
    enforce: 'pre' as const,
    transform(code: string, id: string) {
      if (!id.endsWith('/src/lib/AgentEditor.svelte')) return;
      // SSR desmonta el editor al terminar de renderizar. En su lugar dejamos el formulario
      // abierto y exponemos su guardado real al puente de prueba, sin necesitar navegador.
      // SSR fija los derivados al renderizar: este doble observa el acuse y la conciliación,
      // pero no demuestra reactividad, límites del formulario ni bloqueo visual.
      const guard = "if (blocked || tab === 'files') return;";
      const destroy = 'onDestroy(() => (gone = true));';
      if (code.split(guard).length !== 2 || code.split(destroy).length !== 2) throw new Error('Cambió el editor: revisa el doble SSR');
      if (code.includes("let fileState = $state")) {
        code = code.replace(guard, "if (saving || deleting || applyingHistory || !store.connected || fileState !== 'ready' || tab === 'files') return;");
      }
      return code.replace(destroy, `
        window.saveEditor = async (value: string) => {
          if (original) await loadFiles(original.id);
          name = value;
          await save(new Event('submit'));
          if (error) throw new Error(error);
        };
      `);
    },
    load(id: string) {
      const file = ['store.svelte.ts', 'AgentEditor.svelte'].find(file => id.endsWith(`/src/lib/${file}`));
      if (!ref || !file) return null;
      return execFileSync('git', ['show', `${ref}:apps/desktop/src/lib/${file}`], { encoding: 'utf8' });
    },
  };
}

/** Un store nuevo por escenario (cada `ssrLoadModule` en un servidor nuevo crea el suyo). */
async function withStore(run: (ctx: { store: Json; bridge: ReturnType<typeof fakeBridge>; vite: ViteDevServer }) => Promise<void>) {
  const bridge = fakeBridge();
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
    logLevel: 'silent',
    plugins: [storeAtRef()],
  });
  try {
    const { store } = await vite.ssrLoadModule('/src/lib/store.svelte.ts');
    await store.start();
    bridge.connect();
    await until(() => store.bots.length === 3, 'la primera carga');
    await run({ store, bridge, vite });
  } finally {
    await vite.close();
  }
}

const ids = (store: Json) => store.bots.map(({ id }: Json) => id);
const channelIds = (store: Json) => store.channels.map(({ id }: Json) => id);

test('una ficha que está guardando no se puede abandonar hasta resolver el acuse', async () => {
  await withStore(async ({ store }) => {
    store.view = { kind: 'agent', botId: 'bot-redactor' };
    store.hold = { name: 'Redactor', canSave: false, inFlight: true, blocks: () => true, save: () => {} };
    store.view = { kind: 'chat' };
    assert.equal(store.view.kind, 'agent');
    assert.equal(store.pendingView, null);
    store.hold = { ...store.hold, inFlight: false };
    store.view = { kind: 'chat' };
    assert.equal(store.view.kind, 'agent');
    assert.equal(store.pendingView.kind, 'chat');
  });
});

for (const announced of [true, false]) test(`la baja del principal conserva general con lectura anterior (${announced ? 'saliente anunciado' : 'servidor anterior'})`, async () => {
  await withStore(async ({ store, bridge }) => {
    const principal = bot('bot-coordi', 'Coordi', { channel_id: 'general' });
    const successor = bot('bot-redactor', 'Redactor', { is_front: true });
    bridge.event({ type: 'bot_updated', bot: principal });
    bridge.server.bots = bridge.server.bots.map(b => b.id === principal.id ? principal : b);
    store.current = 'general';
    bridge.holdListBots();
    const loading = store.reload();
    await until(() => bridge.held.length === 1, 'lectura anterior retenida');
    bridge.server.bots = bridge.server.bots.filter(b => b.id !== principal.id).map(b => b.id === successor.id ? successor : b);
    bridge.event({ type: 'bot_updated', bot: successor });
    if (announced) bridge.event({ type: 'bot_updated', bot: { ...principal, is_front: false, channel_id: null } });
    bridge.event({ type: 'bot_deleted', bot_id: principal.id });
    const [read] = bridge.held;
    read.resolve(read.snapshot);
    await loading;
    assert.ok(channelIds(store).includes('general'));
    assert.equal(store.current, 'general');
    assert.equal(store.channel?.id, 'general');
    assert.equal(store.front.id, successor.id);
    assert.ok(channelIds(store).includes(successor.channel_id));
  });
});

test('carga inicial obsoleta conserva general con cliente anterior y eventos actuales', async () => {
  const bridge = fakeBridge();
  const principal = bot('bot-coordi', 'Coordi', { channel_id: 'general' });
  const successor = bot('bot-redactor', 'Redactor', { is_front: true });
  bridge.server.bots = bridge.server.bots.map(b => b.id === principal.id ? principal : b);
  bridge.holdListBots();
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] }, logLevel: 'silent', plugins: [storeAtRef()],
  });
  try {
    const { store } = await vite.ssrLoadModule('/src/lib/store.svelte.ts');
    await store.start();
    bridge.connect();
    await until(() => bridge.held.length === 1, 'primera lectura retenida');
    assert.deepEqual(channelIds(store), []);
    bridge.server.bots = bridge.server.bots.filter(b => b.id !== principal.id).map(b => b.id === successor.id ? successor : b);
    bridge.event({ type: 'bot_updated', bot: successor });
    bridge.event({ type: 'channel_updated', channel: channel('general', 'general') });
    bridge.event({ type: 'bot_updated', bot: { ...principal, is_front: false, channel_id: null } });
    bridge.event({ type: 'bot_deleted', bot_id: principal.id });
    const held = bridge.held.shift()!;
    held.resolve(held.snapshot);
    await until(() => store.teamLoad === 'ready', 'primera lectura aplicada');
    assert.ok(channelIds(store).includes('general'));
    assert.equal(store.channel?.id, 'general');
    assert.equal(store.front.id, successor.id);
    assert.ok(channelIds(store).includes(successor.channel_id));
  } finally { await vite.close(); }
});

test('conciliar una baja sin evento conserva el canal compartido', async () => {
  await withStore(async ({ store }) => {
    const principal = { ...store.botById('bot-coordi'), channel_id: 'general' };
    const successor = { ...store.botById('bot-redactor'), is_front: true };
    store.bots = [principal, ...store.bots.filter((b: Json) => b.id !== principal.id)];
    store.current = 'general';
    store.bots = [successor, ...store.bots.filter((b: Json) => b.id !== principal.id && b.id !== successor.id)];
    assert.ok(channelIds(store).includes('general'));
    assert.equal(store.channel?.id, 'general');
    assert.equal(store.current, 'general');
  });
});

test('una recarga global antigua no repone bajas, no deshace cambios ni oculta altas (#760)', async () => {
  await withStore(async ({ store, bridge }) => {
    // Lo que sí debe venir de la lectura: un cambio sin evento antes de reconectar.
    bridge.server.bots = bridge.server.bots.map((b) => b.id === 'bot-coordi' ? { ...b, name: 'Coordi nuevo' } : b);
    bridge.server.questions = [{ id: 'q-1', bot_id: 'bot-coordi', state: 'pending', kind: 'approval', text: '¿Sigo?', created_at_ms: 1 }];
    bridge.server.grants = [{ id: 'g-1', bot_id: 'bot-investigador', tool: 'Bash', created_at_ms: 1 }];
    bridge.holdListBots();
    bridge.disconnect();
    bridge.connect();
    await until(() => bridge.held.length === 1, 'la lectura retenida');

    // Mientras tanto: baja, cambio de IA, alta de otro cliente con su canal y una pregunta nueva.
    bridge.server.bots = bridge.server.bots.filter(({ id }) => id !== 'bot-redactor');
    bridge.event({ type: 'bot_deleted', bot_id: 'bot-redactor' });
    const codex = { ...bot('bot-investigador', 'Investigador'), engine: 'codex' };
    bridge.event({ type: 'bot_updated', bot: codex });
    const nuevo = bot('bot-asistente', 'Asistente', { template: 'assistant' });
    bridge.event({ type: 'bot_created', bot: nuevo });
    bridge.event({ type: 'channel_created', channel: channel('canal-bot-asistente', 'asistente') });
    bridge.event({ type: 'question_asked', question: { id: 'q-2', bot_id: 'bot-asistente', state: 'pending', kind: 'approval', text: '¿Puedo?', created_at_ms: 2 } });

    const stale = bridge.held.shift()!;
    stale.resolve(stale.snapshot.concat([]));
    await until(() => store.bots.some((b: Json) => b.name === 'Coordi nuevo'), 'la recarga aplicada');

    assert.deepEqual(ids(store), ['bot-coordi', 'bot-investigador', 'bot-asistente']);
    assert.equal(store.bots.find((b: Json) => b.id === 'bot-investigador').engine, 'codex');
    assert.ok(!channelIds(store).includes('canal-bot-redactor'), 'el canal del retirado no vuelve');
    assert.ok(channelIds(store).includes('canal-bot-asistente'), 'el canal del alta se queda');
    // Preguntas y permisos (#783) siguen llegando con la recarga y con sus eventos.
    assert.deepEqual(store.questions.map((q: Json) => q.id).sort(), ['q-1', 'q-2']);
    assert.deepEqual(store.grants.map((g: Json) => g.id), ['g-1']);

    // Un evento posterior a la recarga sigue mandando.
    bridge.event({ type: 'bot_updated', bot: { ...codex, engine: 'claude' } });
    assert.equal(store.bots.find((b: Json) => b.id === 'bot-investigador').engine, 'claude');
  });
});

test('con lecturas solapadas solo vale la de la conexión vigente y no se duplica nada', async () => {
  await withStore(async ({ store, bridge }) => {
    bridge.holdListBots(2);
    bridge.disconnect();
    bridge.connect();
    await until(() => bridge.held.length === 1, 'la primera lectura');
    // Corte durante la lectura: lo que conteste ya no es de esta conexión.
    bridge.disconnect();
    bridge.server.bots = bridge.server.bots.filter(({ id }) => id !== 'bot-redactor');
    bridge.connect();
    await until(() => bridge.held.length === 2, 'la segunda lectura');
    const alta = bot('bot-asistente', 'Asistente');
    bridge.server.bots.push(alta);
    bridge.event({ type: 'bot_created', bot: alta });
    // Reintento del alta: el acuse llega tras el evento (como en la guía del equipo).
    const { mergeCreatedBot } = await import('../src/lib/team-guide.ts');
    store.bots = mergeCreatedBot(store.bots, alta as never, 'reply');

    const [second, first] = [bridge.held.pop()!, bridge.held.pop()!];
    second.resolve(second.snapshot);
    await until(() => !ids(store).includes('bot-redactor'), 'la lectura vigente');
    // La antigua llega la última y contiene al retirado: se descarta entera.
    first.resolve(first.snapshot);
    await settle();
    assert.deepEqual(ids(store), ['bot-coordi', 'bot-investigador', 'bot-asistente']);
  });
});

test('lo cambiado sin conexión llega con la lectura aunque hubiera eventos de antes', async () => {
  await withStore(async ({ store, bridge }) => {
    // Evento de la conexión anterior y después una baja sin evento (la app estaba desconectada).
    bridge.event({ type: 'bot_updated', bot: { ...bot('bot-redactor', 'Redactor'), engine: 'codex' } });
    bridge.disconnect();
    bridge.server.bots = bridge.server.bots
      .filter(({ id }) => id !== 'bot-redactor')
      .map((b) => b.id === 'bot-investigador' ? { ...b, engine: 'codex' } : b);
    bridge.connect();
    await until(() => !ids(store).includes('bot-redactor'), 'la baja ocurrida sin conexión');
    assert.deepEqual(ids(store), ['bot-coordi', 'bot-investigador']);
    assert.equal(store.bots.find((b: Json) => b.id === 'bot-investigador').engine, 'codex');
  });
});

test('un alta confirmada en la guía mientras llega la lectura no desaparece ni resucita al borrarla', async () => {
  await withStore(async ({ store, bridge }) => {
    bridge.holdListBots();
    bridge.disconnect();
    bridge.connect();
    await until(() => bridge.held.length === 1, 'la lectura retenida');
    // Acuse del alta sin evento todavía (la guía asigna store.bots directamente).
    const alta = bot('bot-asistente', 'Asistente');
    bridge.server.bots.push(alta);
    const direct = { ...channel(alta.channel_id, 'asistente'), bot_id: alta.id };
    bridge.server.channels.push(direct);
    const { mergeCreatedBot } = await import('../src/lib/team-guide.ts');
    store.bots = mergeCreatedBot(store.bots, alta as never, 'reply');
    const stale = bridge.held.shift()!;
    stale.resolve(stale.snapshot.filter(({ id }: Json) => id !== 'bot-asistente'));
    await settle();
    assert.deepEqual(ids(store), ['bot-coordi', 'bot-redactor', 'bot-investigador', 'bot-asistente']);
    await store.openBot(alta);
    assert.equal(store.current, direct.name);
    assert.equal(store.activeBot.id, alta.id);
    await store.reload();
    assert.equal(store.current, direct.name);
    assert.equal(store.activeBot.id, alta.id);

    // Y una baja de la misma alta no la repone la siguiente recarga antigua.
    bridge.holdListBots();
    bridge.disconnect();
    bridge.connect();
    await until(() => bridge.held.length === 1, 'otra lectura retenida');
    bridge.server.bots = bridge.server.bots.filter(({ id }) => id !== 'bot-asistente');
    bridge.event({ type: 'bot_deleted', bot_id: 'bot-asistente' });
    const again = bridge.held.shift()!;
    again.resolve(again.snapshot);
    await settle();
    assert.deepEqual(ids(store), ['bot-coordi', 'bot-redactor', 'bot-investigador']);
  });
});

for (const creating of [true, false]) {
  test(`Ajustes conserva el ${creating ? 'alta' : 'cambio de nombre'} sin evento y su directo al reconectar`, async () => {
    await withStore(async ({ store, bridge, vite }) => {
      const { api } = await vite.ssrLoadModule('/src/lib/api.ts');
      const id = creating ? 'bot-pluma' : 'bot-redactor';
      const saved = bot(id, 'Pluma');
      const direct = { ...channel(saved.channel_id, creating ? 'pluma' : 'redactor'), bot_id: id };
      if (!creating) {
        bridge.server.channels[1] = direct;
        await store.reload();
      }
      bridge.holdListBots();
      const loading = store.reload();
      await until(() => bridge.held.length === 1, 'la lectura retenida');
      api.getBotEditSnapshot = async () => ({ bot: JSON.parse(JSON.stringify(store.botById(id))), files: ['SOUL.md', 'AGENTS.md'].map(name => ({ name, content: '', exists: false, max_bytes: 16384, path: '' })) });
      let used = '';
      const save = (method: string) => async () => {
        used = method;
        bridge.server.bots = [...bridge.server.bots.filter(b => b.id !== id), saved];
        if (creating) bridge.server.channels.push(direct);
        return saved;
      };
      api.createBot = save('create');
      api.updateBot = save('update');
      api.updateBotChecked = save('checked');
      api.updateBotComposite = save('composite');
      const { default: Editor } = await vite.ssrLoadModule('/src/lib/AgentEditor.svelte');
      const { render } = await vite.ssrLoadModule('svelte/server');
      void render(Editor, { props: { botId: creating ? null : id } }).body;
      await (window as Json).saveEditor(saved.name);
      if (!process.env.BOT_RELOAD_STORE_REF) assert.equal(used, creating ? 'create' : 'composite');
      assert.equal(store.activeBot.id, id);
      const [old] = bridge.held;
      old.resolve(old.snapshot);
      await loading;
      assert.equal(store.current, direct.name);
      assert.equal(store.activeBot.id, id);
      assert.equal(store.activeBot.name, 'Pluma');
      await store.reload();
      assert.equal(store.activeBot.id, id);
    });
  });
}

for (const wrongOwner of [false, true]) {
  test(`Ajustes reintenta solo el chat tras un alta con directo ${wrongOwner ? 'ajeno' : 'ausente'}`, async () => {
    await withStore(async ({ store, bridge, vite }) => {
      const { api } = await vite.ssrLoadModule('/src/lib/api.ts');
      const saved = bot('bot-pluma', 'Pluma');
      const direct = { ...channel(saved.channel_id, 'pluma'), bot_id: saved.id };
      let creates = 0;
      api.createBot = async () => {
        creates++;
        bridge.server.bots.push(saved);
        return saved;
      };
      const { default: Editor } = await vite.ssrLoadModule('/src/lib/AgentEditor.svelte');
      const { render } = await vite.ssrLoadModule('svelte/server');
      void render(Editor, { props: { botId: null } }).body;
      bridge.holdListBots();
      const loading = store.reload();
      await until(() => bridge.held.length === 1, 'la lectura retenida');
      if (wrongOwner) bridge.server.channels.push({ ...direct, bot_id: 'bot-redactor' });
      const previous = store.current;
      await assert.rejects((window as Json).saveEditor(saved.name), /Agente creado. No se pudo abrir su chat/);
      assert.equal(store.current, previous);
      const [old] = bridge.held;
      old.resolve(old.snapshot);
      await loading;
      bridge.server.channels = [...bridge.server.channels.filter(c => c.id !== direct.id), direct];
      await (window as Json).saveEditor(saved.name);
      assert.equal(creates, 1);
      assert.equal(store.activeBot.id, saved.id);
    });
  });
}

for (const outcome of ['guardada', 'perdida', 'guardada y formulario cambiado'] as const) {
  test(`Ajustes reintenta tras un corte un alta ${outcome} sin duplicar el agente`, async () => {
    await withStore(async ({ store, bridge, vite }) => {
      const { api } = await vite.ssrLoadModule('/src/lib/api.ts');
      const asked: string[] = [];
      let cut = true;
      api.createBot = async (spec: Json) => {
        asked.push(spec.name);
        const id = `bot-nuevo-${asked.length}`;
        const saved = { ...bot(id, spec.name), template: spec.template, engine: spec.engine, capabilities: spec.capabilities,
          mascot: { ...spec.mascot, accessory: 'none' } };
        if (!cut || outcome !== 'perdida') {
          bridge.server.bots.push(saved);
          bridge.server.channels.push({ ...channel(saved.channel_id, id), bot_id: id });
        }
        if (cut) {
          cut = false;
          bridge.disconnect();
          throw new Error('Conexión cortada');
        }
        return saved;
      };
      const { default: Editor } = await vite.ssrLoadModule('/src/lib/AgentEditor.svelte');
      const { render } = await vite.ssrLoadModule('svelte/server');
      void render(Editor, { props: { botId: null } }).body;
      const saveEditor = (window as Json).saveEditor;
      await assert.rejects(saveEditor('Pluma'), /Conexión cortada/);

      // La recarga de la reconexión sigue en curso: al reintentar, la lista compartida es antigua.
      bridge.holdListBots();
      bridge.connect();
      await until(() => bridge.held.length === 1, 'la lectura retenida');
      const added = () => bridge.server.bots.slice(3).map(({ name }) => name);
      if (outcome === 'guardada y formulario cambiado') {
        await assert.rejects(saveEditor('Tinta'), /«Pluma» ya se creó antes del corte/);
        assert.deepEqual(asked, ['Pluma']);
        // Avisada, la persona puede pedir otro agente con los datos nuevos.
        await saveEditor('Tinta');
        assert.deepEqual(added(), ['Pluma', 'Tinta']);
        assert.equal(store.activeBot.name, 'Tinta');
      } else {
        await saveEditor('Pluma');
        assert.deepEqual(asked, outcome === 'perdida' ? ['Pluma', 'Pluma'] : ['Pluma']);
        assert.deepEqual(added(), ['Pluma']);
        assert.equal(store.activeBot.name, 'Pluma');
      }
      const [read] = bridge.held;
      read.resolve(read.snapshot);
      await settle();
      assert.equal(store.bots.filter((b: Json) => b.name === 'Pluma').length, 1);
    });
  });
}

test('si la lista no se puede leer al reintentar, Ajustes no pide otra alta', async () => {
  await withStore(async ({ vite }) => {
    const { api } = await vite.ssrLoadModule('/src/lib/api.ts');
    let creates = 0;
    api.createBot = async () => { creates++; throw new Error('Sin acuse'); };
    api.listBots = async () => { throw new Error('Lista ilegible'); };
    const { default: Editor } = await vite.ssrLoadModule('/src/lib/AgentEditor.svelte');
    const { render } = await vite.ssrLoadModule('svelte/server');
    void render(Editor, { props: { botId: null } }).body;
    await assert.rejects((window as Json).saveEditor('Pluma'), /Sin acuse/);
    await assert.rejects((window as Json).saveEditor('Pluma'), /Lista ilegible/);
    assert.equal(creates, 1);
  });
});

test('un acuse del editor no pisa una edición o baja posterior', async () => {
  await withStore(async ({ store, bridge, vite }) => {
    const { api } = await vite.ssrLoadModule('/src/lib/api.ts');
    const saved = bot('bot-redactor', 'Pluma');
    api.updateBot = async () => saved;
    const editing = store.saveAgent(saved.id, { name: saved.name });
    bridge.event({ type: 'bot_updated', bot: { ...saved, name: 'Tinta' } });
    await editing;
    assert.equal(store.botById(saved.id).name, 'Tinta');
    const deleting = store.saveAgent(saved.id, { name: saved.name });
    bridge.event({ type: 'bot_deleted', bot_id: saved.id });
    await deleting;
    assert.ok(!ids(store).includes(saved.id));
  });
});

test('sin directo confirmado para ese bot se conserva el chat y se avisa', async () => {
  await withStore(async ({ store, bridge }) => {
    const alta = bot('bot-asistente', 'Asistente');
    store.bots = [...store.bots, alta];
    await store.open('investigador');
    await store.openBot(alta);
    assert.equal(store.current, 'investigador');
    assert.match(store.notice, /Asistente/);

    store.notice = '';
    const wrong = { ...channel(alta.channel_id, 'otro'), bot_id: 'bot-redactor' };
    bridge.server.channels.push(wrong);
    await store.openBot(alta);
    assert.equal(store.current, 'investigador');
    assert.match(store.notice, /Asistente/);
    assert.ok(!channelIds(store).includes(wrong.id));
  });
});

test('la apertura libera la navegación solo cuando el directo está confirmado', async () => {
  await withStore(async ({ store, bridge, vite }) => {
    const alta = bot('bot-asistente', 'Asistente');
    store.bots = [...store.bots, alta];
    store.view = { kind: 'agent', botId: null };
    store.hold = { inFlight: true, blocks: () => true };
    const beforeNavigate = () => { store.hold = null; };
    assert.equal(await store.openBot(alta, { welcome: true, beforeNavigate }), false);
    assert.ok(store.hold);
    assert.equal(store.view.kind, 'agent');

    const direct = { ...channel(alta.channel_id, 'asistente'), bot_id: alta.id };
    const { api } = await vite.ssrLoadModule('/src/lib/api.ts');
    let release!: (channels: Json[]) => void;
    api.listChannels = () => new Promise(resolve => { release = resolve; });
    const opening = store.openBot(alta, { welcome: true, beforeNavigate });
    const previous = store.current;
    await store.open('investigador');
    assert.equal(await store.openBot(store.botById('bot-coordi')), false);
    assert.equal(await store.openBot(store.botById('bot-redactor')), false);
    assert.equal(store.view.kind, 'agent');
    assert.equal(store.current, previous);
    assert.ok(store.hold);
    release([...bridge.server.channels, direct]);
    assert.equal(await opening, true);
    assert.equal(store.view.kind, 'chat');
    assert.equal(store.current, 'asistente');
  });
});

test('una consulta del directo respeta otra selección, el archivo y una baja mientras espera', async () => {
  await withStore(async ({ store, bridge }) => {
    const alta = bot('bot-asistente', 'Asistente');
    store.bots = [...store.bots, alta];
    const direct = { ...channel(alta.channel_id, 'asistente'), bot_id: alta.id };
    bridge.server.channels.push(direct);
    const first = store.openBot(alta);
    await store.open('investigador');
    await first;
    assert.equal(store.current, 'investigador');

    const welcome = store.openBot(alta, { welcome: true });
    bridge.event({ type: 'channel_updated', channel: { ...direct, archived: true } });
    await welcome;
    assert.equal(store.current, 'investigador');
    assert.ok(!channelIds(store).includes(alta.channel_id));
    assert.match(store.notice, /Asistente/);

    store.notice = '';
    const second = store.openBot(alta);
    bridge.event({ type: 'bot_deleted', bot_id: alta.id });
    await second;
    assert.equal(store.current, 'investigador');
    assert.ok(!channelIds(store).includes(alta.channel_id));
    assert.match(store.notice, /Asistente/);
  });
});

test('el canal directo llega antes que el bot y abre el chat con el destinatario correcto', async () => {
  await withStore(async ({ store, bridge }) => {
    bridge.holdListBots();
    const loading = store.reload();
    const alta = bot('bot-asistente', 'Asistente');
    bridge.event({ type: 'channel_created', channel: { ...channel(alta.channel_id, 'asistente'), bot_id: alta.id } });
    const [read] = bridge.held;
    read.resolve(read.snapshot);
    await loading;
    bridge.event({ type: 'bot_created', bot: alta });
    await store.openBot(alta);
    assert.equal(store.current, 'asistente');
    assert.equal(store.activeBot.id, alta.id);
  });
});

test('se conservan altas, cambios y archivos de canales públicos durante la lectura', async () => {
  await withStore(async ({ store, bridge }) => {
    const old = channel('publico', 'antes');
    const archived = channel('archivo', 'archivo');
    bridge.server.channels.push(old, archived);
    await store.reload();
    bridge.holdListBots();
    const loading = store.reload();
    bridge.event({ type: 'channel_created', channel: channel('nuevo', 'nuevo') });
    bridge.event({ type: 'channel_updated', channel: { ...old, name: 'ahora' } });
    bridge.event({ type: 'channel_updated', channel: { ...archived, archived: true } });
    const [read] = bridge.held;
    read.resolve(read.snapshot);
    await loading;
    assert.ok(channelIds(store).includes('nuevo'));
    assert.ok(!channelIds(store).includes('archivo'));
    assert.equal(store.channels.find((c: Json) => c.id === old.id).name, 'ahora');
    await store.reload();
    assert.deepEqual(channelIds(store), bridge.server.channels.map(c => c.id));
  });
});

for (const olderFirst of [true, false]) {
  test(`dos recargas sin corte, responde primero la ${olderFirst ? 'antigua' : 'nueva'}`, async () => {
    await withStore(async ({ store, bridge }) => {
      bridge.holdListBots(2);
      bridge.server.bots[0].name = 'Obsoleto';
      const first = store.reload();
      bridge.server.bots[0].name = 'Nuevo';
      bridge.server.bots.splice(1, 1);
      bridge.server.channels.splice(1, 1);
      const second = store.reload();
      const [old, recent] = bridge.held;
      if (olderFirst) {
        old.resolve(old.snapshot);
        await first;
        assert.equal(store.front.name, 'Coordi');
      }
      recent.resolve(recent.snapshot);
      await second;
      if (!olderFirst) {
        old.resolve(old.snapshot);
        await first;
      }
      assert.equal(store.front.name, 'Nuevo');
      assert.ok(!ids(store).includes('bot-redactor'));
      assert.ok(!channelIds(store).includes('canal-bot-redactor'));
    });
  });
}

test('una lectura estable de la guía confirma bajas y ediciones sin evento', async () => {
  await withStore(async ({ store, bridge }) => {
    bridge.holdListBots();
    const loading = store.reload();
    // TeamSetup comparte la lista completa tras comprobar que sigue vigente.
    store.bots = [bot('bot-coordi', 'Nuevo'), bot('bot-investigador', 'Investigador')];
    const [read] = bridge.held;
    read.resolve(read.snapshot);
    await loading;
    assert.deepEqual(ids(store), ['bot-coordi', 'bot-investigador']);
    assert.equal(store.front.name, 'Nuevo');
    assert.ok(!channelIds(store).includes('canal-bot-redactor'));
    assert.equal(store.states['bot-redactor'], undefined);
    await store.reload();
    assert.ok(ids(store).includes('bot-redactor'));
    assert.equal(store.front.name, 'Coordi');
  });
});

test('sustituir el equipo conserva el chat abierto si el canal sigue en la lista', async () => {
  await withStore(async ({ store, bridge }) => {
    store.current = 'redactor';
    bridge.holdListBots();
    const loading = store.reload();
    const target = bot('nuevo', 'Nuevo', { channel_id: 'canal-bot-redactor' });
    store.bots = [store.front, target];
    const [read] = bridge.held;
    read.resolve(read.snapshot);
    await loading;
    assert.equal(store.current, 'redactor');
    assert.equal(store.activeBot.id, target.id);
  });
});

test('la actividad reciente se conserva hasta otra lectura y desaparece al retirar el bot', async () => {
  await withStore(async ({ store, bridge }) => {
    bridge.holdListBots();
    const loading = store.reload();
    bridge.event({ type: 'bot_state_changed', bot_id: 'bot-investigador', state: 'working' });
    bridge.event({ type: 'bot_deleted', bot_id: 'bot-redactor' });
    const [read] = bridge.held;
    read.resolve(read.snapshot);
    await loading;
    assert.equal(store.states['bot-investigador'], 'working');
    assert.equal(store.states['bot-redactor'], undefined);
    await store.reload();
    assert.equal(store.states['bot-investigador'], 'idle');
  });
});

test('la barra lateral muestra el equipo conciliado tras la recarga, sin editarla', async () => {
  await withStore(async ({ store, bridge, vite }) => {
    bridge.holdListBots();
    bridge.disconnect();
    bridge.connect();
    await until(() => bridge.held.length === 1, 'la lectura retenida');
    bridge.server.bots = bridge.server.bots.filter(({ id }) => id !== 'bot-redactor');
    bridge.event({ type: 'bot_deleted', bot_id: 'bot-redactor' });
    const alta = bot('bot-asistente', 'Asistente');
    bridge.server.bots.push(alta);
    bridge.event({ type: 'bot_created', bot: alta });
    const stale = bridge.held.shift()!;
    stale.resolve(stale.snapshot);
    await settle();

    const [{ default: Sidebar }, { render }] = await Promise.all([
      vite.ssrLoadModule('/src/lib/Sidebar.svelte'),
      vite.ssrLoadModule('svelte/server'),
    ]);
    const body = render(Sidebar, { props: {} }).body;
    assert.match(body, /Asistente/);
    assert.doesNotMatch(body, /Redactor/);
    assert.match(body, /Investigador/);
  });
});
