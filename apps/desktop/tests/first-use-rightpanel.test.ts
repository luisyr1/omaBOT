import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { createServer } from './vite-server.ts';

// La galería monta App con dos bots ficticios y el puente Tauri simulado.
test('Primer encargo con teclado en el panel derecho', { timeout: 90000 }, async t => {
  for (const program of ['chromium', 'chromedriver']) {
    if (spawnSync(program, ['--version']).status !== 0) return t.skip(`Falta ${program}`);
  }
  const cacheDir = await mkdtemp(join(tmpdir(), 'right-panel-'));
  const vite = await createServer({
    cacheDir, server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(async () => {
    await vite.close();
    await rm(cacheDir, { recursive: true, force: true });
  });
  try {
    await vite.listen();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'EPERM') return t.skip('Puerto local bloqueado');
    throw error;
  }
  const driver = spawn('chromedriver', ['--port=0']);
  t.after(() => driver.kill());
  const lines = createInterface({ input: driver.stdout });
  let port: string | undefined;
  for await (const line of lines) {
    port = line.match(/started successfully on port (\d+)/)?.[1];
    if (port) break;
  }
  assert.ok(port, 'ChromeDriver debe arrancar');
  const request = async (path: string, body?: unknown) => {
    const response = await fetch(`http://127.0.0.1:${port}/session${path}`, {
      method: body === undefined ? 'DELETE' : 'POST',
      headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    });
    const { value } = await response.json();
    assert.ok(response.ok, value?.message);
    return value;
  };
  for (const width of [480, 1280]) await t.test(`de Coordi a Redactor a ${width} px`, async t => {
    const { sessionId } = await request('', { capabilities: { alwaysMatch: {
      browserName: 'chrome', 'goog:chromeOptions': { args: ['--headless=new', '--disable-dev-shm-usage'] },
    } } });
    t.after(() => request('/' + sessionId));
    const post = (path: string, body: unknown) => request('/' + sessionId + path, body);
    const run = (script: string) => post('/execute/sync', { script, args: [] });
    const waitFor = async (condition: string) => {
      for (let i = 0; i < 100; i++) {
        if (await run('return ' + condition)) return;
        await delay(50);
      }
      assert.fail(condition + ' · foco en ' + await run('return document.activeElement.outerHTML.slice(0, 150)'));
    };
    const press = (...keys: string[]) => post('/actions', { actions: [{
      type: 'key', id: 'keyboard', actions: [
        ...keys.map(value => ({ type: 'keyDown', value })),
        ...keys.reverse().map(value => ({ type: 'keyUp', value })),
      ],
    }] });
    const enter = '\uE007', tab = '\uE004', left = '\uE012', right = '\uE014', ctrl = '\uE009', shift = '\uE008';
    const focused = (selector: string) => waitFor(`document.activeElement.matches('${selector}') &&
      document.activeElement.checkVisibility() && !document.activeElement.closest('[hidden], [inert]')`);
    const open = async (name: string) => {
      await focused('#msg');
      // El número de controles del chat depende de la conversación y del ancho.
      for (let i = 0; i < 30; i++) {
        await press(shift, tab);
        const id = await run(`
          const el = document.activeElement;
          if (el === document.body || !el.checkVisibility() || el.closest('[hidden], [inert]'))
            throw new Error('El foco salió del chat o llegó a un control oculto');
          return el.id;
        `);
        if (id === 'right-panel-toggle') break;
      }
      await focused('#right-panel-toggle[aria-expanded=false]');
      await press(enter);
      await focused('#right-tab-bot[aria-selected=true]');
      assert.equal(await run('return document.querySelector("#right-bot h2")?.innerText.trim()'), name);
      assert.equal(await run('return document.querySelector("#right-attention").hidden'), true);
    };

    const checkDelegation = async () => {
      await press(right);
      await focused('#right-tab-attention[aria-selected=true]');
      await waitFor(`document.querySelector("#right-attention .delegations")?.innerText
        .includes("Redactor trabaja en «Resumir la reunión de ayer».")`);
    };

    await post('/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride',
      params: { width, height: 800, deviceScaleFactor: 1, mobile: false } });
    await post('/url', { url: vite.resolvedUrls!.local[0] + 'e2e/journey-gallery.html?start=chat' });
    assert.equal(await run('return innerWidth'), width);
    await waitFor('window.__journey?.team.length === 2 && document.querySelector("#msg:enabled")');
    const input = await post('/element', { using: 'css selector', value: '#msg' });
    await post('/element/' + Object.values(input)[0] + '/value', { text: 'Resume en tres puntos la reunión de ayer' });
    await press(enter);
    await waitFor('window.__journey.sent.length === 1');
    await waitFor('document.body.innerText.includes("Resumir la reunión de ayer")');
    await open('Coordi');
    await checkDelegation();
    await press(tab);
    await focused('#right-panel .close');
    await press(enter);
    await focused('#right-panel-toggle[aria-expanded=false]');
    assert.equal(await run('return document.querySelector("#right-panel")'), null);
    await press(ctrl, '2');
    await waitFor('document.querySelector("label[for=msg]")?.textContent.includes("Redactor")');
    await open('Redactor');
    assert.equal(await run('return document.querySelector("#right-bot .hero p")?.innerText.trim()'),
      'Redactor · Trabajando');
    await checkDelegation();
    await press(left);
    await focused('#right-tab-bot[aria-selected=true]');
    await press(tab);
    await focused('#right-panel .close');
    await press(tab);
    await focused('#right-bot');
  });
});
