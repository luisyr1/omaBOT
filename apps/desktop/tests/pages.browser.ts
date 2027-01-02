import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('Páginas aísla el HTML hostil por canal y revisión sin cargar recursos', { timeout: 90000 }, async t => {
  for (const bin of ['chromium', 'chromedriver']) {
    if (spawnSync(bin, ['--version'], { stdio: 'ignore' }).status !== 0) return t.skip('Falta ' + bin);
  }
  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(() => vite.close());
  const requests: string[] = [];
  vite.httpServer!.on('request', req => {
    if (req.url?.startsWith('/sonda')) requests.push(req.url);
  });
  try {
    await vite.listen();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'EPERM') return t.skip('El entorno bloquea el puerto local');
    throw error;
  }
  const port = (vite.httpServer!.address() as AddressInfo).port;
  const driver = spawn('chromedriver', ['--port=0', '--allowed-ips=127.0.0.1'], { stdio: ['ignore', 'pipe', 'ignore'] });
  let base = '';
  let session = '';
  async function command(route: string, body?: unknown) {
    const response = await fetch(base + session + route, {
      method: body === undefined ? 'DELETE' : 'POST',
      headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
    });
    const { value } = await response.json() as { value: any };
    if (!response.ok) throw new Error(value.message);
    return value;
  }
  try {
    for await (const line of createInterface({ input: driver.stdout! })) {
      const driverPort = line.match(/started successfully on port (\d+)/)?.[1];
      if (driverPort) { base = `http://127.0.0.1:${driverPort}/session`; break; }
    }
    assert.ok(base, 'ChromeDriver no arrancó');
    const { sessionId } = await command('', { capabilities: { alwaysMatch: {
      'goog:chromeOptions': { args: ['--headless=new', '--disable-dev-shm-usage', '--disable-background-networking'] },
    } } });
    session = '/' + sessionId;
    await command('/url', { url: `http://127.0.0.1:${port}/tests/fixtures/pages.html` });
    const advance = async () => {
      const result = await command('/execute/async', { args: [], script: `
        const done = arguments[0];
        window.steps.next().then(done, error => done({ failure: String(error) }));
      ` });
      assert.equal(result.failure, undefined);
      return result;
    };
    for (const name of ['uno-1', 'uno-2', 'dos-4']) {
      assert.equal((await advance()).done, false);
      await command('/frame', { id: 0 });
      const heading = await command('/execute/sync', { args: [], script: `
        const h = document.querySelector('h2');
        return h?.checkVisibility({ visibilityProperty: true, opacityProperty: true }) &&
          h.getBoundingClientRect().height > 0 && h.innerText;
      ` });
      assert.equal(heading, name);
      await command('/frame/parent', {});
    }
    const list = (channel: string) => ['request', 'list_channel_pages', channel, null];
    const read = (channel: string) => ['request', 'get_channel_page', channel, 'winter'];
    const calls = (await advance()).value;
    assert.ok(calls.some((call: unknown[]) => JSON.stringify(call) === JSON.stringify(list('uno'))));
    assert.ok(calls.some((call: unknown[]) => JSON.stringify(call) === JSON.stringify(read('uno'))));
    assert.ok(calls.some((call: unknown[]) => JSON.stringify(call) === JSON.stringify(list('dos'))));
    assert.ok(calls.some((call: unknown[]) => JSON.stringify(call) === JSON.stringify(read('dos'))));
    assert.deepEqual(requests, []);
  } finally {
    try { if (session) await command(''); } finally { driver.kill(); }
  }
});
