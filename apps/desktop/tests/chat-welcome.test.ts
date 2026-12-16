import assert from 'node:assert/strict';
import test from 'node:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { createServer } from './vite-server.ts';

test('la bienvenida solo ofrece repartir el trabajo con un compañero confirmado', async (t) => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  const [{ default: Chat }, { store }, { render }] = await Promise.all([
    vite.ssrLoadModule('/src/lib/Chat.svelte'),
    vite.ssrLoadModule('/src/lib/store.svelte.ts'),
    vite.ssrLoadModule('svelte/server'),
  ]);
  const coord = {
    id: 'principal', name: 'Coordi', engine: 'fake', mascot_seed: 1, created_at_ms: 0,
    is_front: true, capabilities: ['coordination'],
  };
  const other = { ...coord, id: 'otro', name: 'Lupa', is_front: false, capabilities: [] };
  const general = { id: 'canal', name: 'general', created_at_ms: 0 };
  Object.assign(globalThis, {
    window: { crypto, addEventListener() {} },
    document: { addEventListener() {}, visibilityState: 'hidden', documentElement: { classList: { toggle() {} } } },
  });
  let bots = Promise.withResolvers<unknown[]>();
  mockIPC((cmd) => {
    if (cmd === 'connection') return { state: 'connecting', socket: 'simulado' };
    if (cmd === 'visibility') return false;
    if (cmd === 'status') return { default_engine: 'fake' };
    if (cmd === 'list_bots') return bots.promise;
    if (cmd === 'list_channels') return [general];
    if (cmd === 'take_link') return null;
    if (cmd === 'request') return {
      messages: [], reactions: [], tasks: [], items: [], unread: [], snoozes: [], plugins: [],
      questions: [], templates: [], groups: [], proposals: [], grants: [], suggestions: [],
      queue: [], briefs: [], skills: [], engines: [], gateways: [],
    };
    return [];
  }, { shouldMockEvents: true });
  const connection = (state: string) => emit('omabot:connection', { state, socket: 'simulado' });
  const reload = store.reload.bind(store);
  let pending = Promise.resolve();
  store.reload = () => (pending = reload());
  t.after(async () => {
    clearMocks();
    store.reload = reload;
    Reflect.deleteProperty(globalThis, 'window');
    Reflect.deleteProperty(globalThis, 'document');
    await vite.close();
  });
  await store.start();
  await connection('connected');
  bots.resolve([coord]);
  await pending;
  assert.equal(store.notice, null);
  assert.equal(store.teamLoad, 'ready');
  const chat = () => render(Chat).body.replace(/<[^>]*>/g, ' ');
  const withoutTeam = () => {
    const html = chat();
    assert.match(html, /Prueba tu primer encargo/);
    assert.match(html, /respuesta aparecerá aquí/);
    assert.doesNotMatch(html, /repart|pasa el mensaje/i);
  };

  withoutTeam();

  store.status = null;
  store.bots = [coord, other];
  withoutTeam();

  store.status = { bots: 2 };
  assert.match(chat(), /puedo repartir el trabajo con el equipo/);
  await t.test('un corte sin render intermedio invalida la lista y la respuesta anterior', async () => {
    const previous = Promise.withResolvers<unknown[]>();
    bots = previous;
    const stale = store.reload();
    bots = Promise.withResolvers();
    await Promise.all([connection('disconnected'), connection('connected')]);
    assert.equal(store.connected, true);
    assert.equal(store.teamLoad, 'loading');
    withoutTeam();
    previous.resolve([coord, other]);
    await stale;
    assert.equal(store.teamLoad, 'loading');
    withoutTeam();
    bots.reject(new Error('Lectura vigente fallida'));
    await pending;
    assert.equal(store.teamLoad, 'error');
    withoutTeam();

    bots = Promise.withResolvers();
    const retry = store.reload();
    bots.resolve([coord, other]);
    await retry;
    assert.match(chat(), /puedo repartir el trabajo con el equipo/);
  });

  await connection('disconnected');
  const offline = chat();
  assert.match(offline, /Comprobar conexión/);
  assert.doesNotMatch(offline, /repart|Prueba tu primer encargo/i);

  bots = Promise.withResolvers();
  await connection('connected');
  bots.resolve([coord]);
  await pending;
  withoutTeam();
  store.bots = [coord, other];
  assert.match(chat(), /puedo repartir el trabajo con el equipo/);
  store.bots = [{ ...coord, capabilities: [] }, other];
  withoutTeam();

  store.bots = [coord, other];
  store.channels[0].reply_mode = 'coordinator';
  store.channels[0].members = [coord.id];
  withoutTeam();
  store.channels[0].members = [coord.id, other.id];
  assert.match(chat(), /responde o pasa el mensaje a otro miembro/);
  store.channels[0].max_bot_replies = 0;
  assert.match(chat(), /Coordina Coordi/);
  assert.doesNotMatch(chat(), /pasa el mensaje/);
  store.channels[0].max_bot_replies = 1;
  assert.match(chat(), /responde o pasa el mensaje a otro miembro/);
  await connection('disconnected');
  assert.doesNotMatch(chat(), /repart|pasa el mensaje/i);
});
