import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('Modelos confirma el paso manual vigente y cabe en una tarjeta estrecha', { timeout: 90000 }, async t => {
  for (const bin of ['chromium', 'chromedriver']) {
    const version = spawnSync(bin, ['--version'], { encoding: 'utf8' });
    if (version.error?.code === 'ENOENT') return t.skip(`Falta ${bin}; no se comprueba la confirmación en navegador`);
    if (version.error) throw version.error;
    assert.equal(version.status, 0, `${bin} --version falló (señal: ${version.signal ?? 'ninguna'}): ${version.stderr}`);
  }
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  t.after(() => vite.close());
  await vite.listen();
  const driver = spawn('chromedriver', ['--port=0', '--allowed-ips=127.0.0.1'], { stdio: ['ignore', 'pipe', 'ignore'] });
  let base = '';
  let session = '';
  const request = async (method: string, route: string, body?: unknown) => {
    const response = await fetch(base + session + route, { method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
    const { value } = await response.json() as { value: any };
    if (!response.ok) throw Error(value?.message ?? 'Error de WebDriver');
    return value;
  };
  try {
    for await (const line of createInterface({ input: driver.stdout! })) {
      const port = line.match(/started successfully on port (\d+)/)?.[1];
      if (port) { base = `http://127.0.0.1:${port}/session`; break; }
    }
    assert.ok(base);
    session = '/' + (await request('POST', '', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
      args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=320,800'],
    } } } })).sessionId;
    await request('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: {
      width: 320, height: 800, deviceScaleFactor: 1, mobile: false,
    } });
    const port = (vite.httpServer!.address() as { port: number }).port;
    await request('POST', '/url', { url: `http://127.0.0.1:${port}/tests/fixtures/models-confirmation.html` });
    const result = await request('POST', '/execute/async', { args: [], script: `
      const done = arguments[arguments.length - 1];
      const start = () => window.checkModels ? window.checkModels().then(done, error => done('ERROR: ' + error)) : setTimeout(start, 20);
      start();
    ` });
    assert.equal(result, 'ok');
  } finally {
    try { if (session) await request('DELETE', ''); } finally { driver.kill(); }
  }
});
