// Un mensaje programado llega como aviso de escritorio: del suceso del servicio a
// `api.notify`, con el almacén real de la app y datos ficticios.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer as createNetServer } from 'node:net';
import { after, before, test } from 'node:test';
import { createServer } from './vite-server.ts';

const ready = ['chromedriver', 'chromium'].every((name) => spawnSync(name, ['--version'], { stdio: 'ignore' }).status === 0);
let vite: Awaited<ReturnType<typeof createServer>>;
let driver: ReturnType<typeof spawn> | undefined;
let session = '';
let port = 0;

async function wd(method: string, route: string, body?: unknown): Promise<any> {
  const response = await fetch(`http://127.0.0.1:${port}${route}`, { method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
  const result = await response.json() as { value?: any };
  if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
  return result.value;
}

before(async () => {
  if (!ready) return;
  vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, logLevel: 'error', optimizeDeps: { noDiscovery: true, include: [] } });
  await vite.listen();
  const server = createNetServer();
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  port = (server.address() as { port: number }).port;
  await new Promise((resolve) => server.close(resolve));
  driver = spawn('chromedriver', [`--port=${port}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
  const deadline = Date.now() + 12_000;
  while (!(await wd('GET', '/status').then((s) => s.ready, () => false))) {
    if (Date.now() > deadline) throw new Error('ChromeDriver no arranca');
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
    args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage'] } } } })).sessionId;
  await wd('POST', `/session/${session}/url`, { url: `http://127.0.0.1:${(vite.httpServer?.address() as { port: number }).port}/tests/fixtures/browser-handoff.html?view=chat` });
});
after(async () => {
  if (session) await wd('DELETE', `/session/${session}`).catch(() => {});
  driver?.kill('SIGTERM');
  await vite?.close();
});

/** Entrega una ejecución al almacén y devuelve los avisos que salen. */
const deliver = (over: object, watching = false) => wd('POST', `/session/${session}/execute/sync`, { args: [over, watching], script: `
  const [over, watching] = arguments;
  return Promise.all([import('/src/lib/store.svelte.ts'), import('/src/lib/api.ts')]).then(async ([{ store }, { api }]) => {
    const sent = [];
    api.notify = async (title, body, key, urgency, channelId) => { sent.push({ title, body, key, urgency, channelId }); };
    document.hasFocus = () => true;
    store.bots = [{ id: 'gota', name: 'Gota', channel_id: 'c-gota' }];
    store.channels = [{ id: 'c-gota', name: 'gota', kind: 'direct' }];
    store.current = 'gota';
    store.visible = true;
    store.view = { kind: watching ? 'chat' : 'routines' };
    store.apply({ type: 'routine_run', run: { id: 'r1', routine_id: 'x', bot_id: 'gota', reason: 'schedule', status: 'ok', started_at_ms: 1, report: '**Bebe** un vaso de agua', ...over } });
    await new Promise((resolve) => setTimeout(resolve, 50));
    return sent;
  });` });

test('un mensaje programado sale como aviso y abre su chat; en silencio o ya a la vista, no', { skip: !ready && 'Chromium y ChromeDriver no están instalados', timeout: 90_000 }, async () => {
  assert.deepEqual(await deliver({ status: 'silent' }), []);
  assert.deepEqual(await deliver({}, true), [], 'con su chat delante no avisa');
  // La última: el límite de un aviso cada 15 s empieza a contar aquí.
  assert.deepEqual(await deliver({}), [{ title: 'omaBOT · Gota', body: 'Bebe un vaso de agua', key: 'routine:r1', urgency: 'normal', channelId: 'c-gota' }]);
});

/** Con un aviso recién enviado, el segundo espera en la cola; `change` ocurre mientras tanto. */
const queued = async (change: string) => {
  // Página nueva: el límite de avisos empieza de cero.
  await wd('POST', `/session/${session}/refresh`, {});
  return wd('POST', `/session/${session}/execute/sync`, { args: [], script: `
  return Promise.all([import('/src/lib/store.svelte.ts'), import('/src/lib/api.ts')]).then(async ([{ store }, { api }]) => {
    const sent = [];
    api.notify = async (title, body) => { sent.push(body); };
    document.hasFocus = () => true;
    store.bots = [{ id: 'gota', name: 'Gota', channel_id: 'c-gota' }];
    store.channels = [{ id: 'c-gota', name: 'gota', kind: 'direct' }];
    store.current = 'gota';
    store.visible = true;
    store.view = { kind: 'routines' };
    store.setNotify({ enabled: true, off: [] });
    // El plazo se dispara a mano: no se espera de verdad.
    const real = window.setTimeout;
    const timers = [];
    window.setTimeout = (fn, ms) => timers.push({ fn, ms });
    const run = (id, report) => store.apply({ type: 'routine_run', run: { id, routine_id: 'x', bot_id: 'gota', reason: 'schedule', status: 'ok', started_at_ms: 1, report } });
    run('a', 'primero');
    run('b', 'segundo');
    window.setTimeout = real;
    const before = [...sent];
    ${change}
    for (const timer of timers) if (timer.ms > 14_000 && timer.ms <= 15_000) timer.fn();
    return { before, after: sent.slice(before.length) };
  });` });
};

test('lo que espera en la cola se vuelve a comprobar al enviarlo', { skip: !ready && 'Chromium y ChromeDriver no están instalados', timeout: 90_000 }, async () => {
  assert.deepEqual(await queued(''), { before: ['primero'], after: ['segundo'] });
  assert.deepEqual(await queued("store.setNotify({ enabled: true, off: ['routine_message'] });"), { before: ['primero'], after: [] }, 'avisos apagados mientras espera');
  assert.deepEqual(await queued("store.view = { kind: 'chat' };"), { before: ['primero'], after: [] }, 'chat abierto mientras espera');
});
