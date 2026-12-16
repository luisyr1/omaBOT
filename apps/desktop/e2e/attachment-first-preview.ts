// Desde apps/desktop: node e2e/attachment-first-preview.ts
// La galería monta la app con el puente Tauri ficticio del primer encargo.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';

test('La primera imagen se abre con teclado y se cierra sin activar el chat', { timeout: 60000 }, async (t) => {
  const probe = createServer();
  try {
    probe.listen(0, '127.0.0.1');
    await once(probe, 'listening');
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
    t.skip('El entorno bloquea los puertos locales de Vite y ChromeDriver');
    return;
  } finally {
    probe.close();
  }
  const { createServer: createViteServer } = await import('vite');
  const vite = await createViteServer({ server: { host: '127.0.0.1', port: 0, strictPort: false } });
  t.after(() => vite.close());
  await vite.listen();
  const url = new URL('/e2e/journey-gallery.html?start=chat', vite.resolvedUrls!.local[0]);
  const driver = spawn('chromedriver', ['--port=0']);
  t.after(() => { driver.kill(); });
  const lines = createInterface({ input: driver.stdout });
  await once(driver, 'spawn');
  let port: string | undefined;
  for await (const line of lines) {
    port = /started successfully on port (\d+)/.exec(line)?.[1];
    if (port) break;
  }
  assert.ok(port, 'ChromeDriver no arrancó');
  async function request(route: string, body?: unknown) {
    const response = await fetch(`http://127.0.0.1:${port}/session${route}`, {
      method: body === undefined ? 'DELETE' : 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    });
    const { value } = await response.json();
    assert.ok(response.ok, value?.message);
    return value;
  }
  const { sessionId } = await request('', { capabilities: { alwaysMatch: {
    browserName: 'chrome', 'goog:chromeOptions': { args: ['--headless=new', '--disable-background-networking'] },
  } } });
  const command = (path: string, body: unknown) => request(`/${sessionId}${path}`, body);
  const run = (script: string) => command('/execute/sync', { script, args: [] });
  const press = (...keys: string[]) => command('/actions', { actions: [{
    type: 'key', id: 'teclado', actions: [
      ...keys.map(value => ({ type: 'keyDown', value })),
      ...keys.reverse().map(value => ({ type: 'keyUp', value })),
    ],
  }] });
  const waitFor = async (condition: string) => {
    for (let i = 0; i < 100; i++) {
      if (await run(`return !!(${condition})`)) return;
      await delay(50);
    }
    assert.fail(condition);
  };
  const enter = '\uE007', escape = '\uE00C', tab = '\uE004', shift = '\uE008', ctrl = '\uE009';
  try {
    for (const width of [480, 1280]) {
      await command('/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride',
        params: { width, height: 800, deviceScaleFactor: 1, mobile: false } });
      await command('/url', { url: url.href });
      await waitFor('window.__journey && document.querySelector("#msg")');
      await run(`return import('/src/lib/store.svelte.ts').then(({ store }) => {
        const canvas = document.createElement('canvas');
        canvas.width = 900;
        canvas.height = 600;
        const ctx = canvas.getContext('2d');
        ctx.fillStyle = '#9ece6a';
        ctx.fillRect(0, 0, 900, 600);
        const image = { id: 'huerto', kind: 'image', name: 'boceto-huerto.png', mime: 'image/png', size: 4096 };
        store.thumbs[image.id] = canvas.toDataURL();
        store.apply({ type: 'message_created', message: {
          id: 'entrega', channel_id: store.channel.id, author: { kind: 'bot', bot_id: 'bot-coordi' },
          text: 'Aquí tienes el boceto.', created_at_ms: Date.now(), attachments: [image],
        } });
        window.previewStore = store;
      })`);
      await waitFor(`document.querySelector('button img[alt="boceto-huerto.png"]')?.naturalWidth`);
      await run(`window.thumb = document.querySelector('button img[alt="boceto-huerto.png"]').closest('button');
        thumb.focus()`);
      for (const close of [escape, enter]) {
        await press(enter);
        await waitFor(`document.querySelector('dialog:modal[aria-label="boceto-huerto.png"]')`);
        await waitFor(`document.querySelector('dialog:modal img[alt="boceto-huerto.png"]')?.naturalWidth`);
        const focused = `document.activeElement.matches('dialog button') && document.activeElement.innerText.trim() === 'Cerrar'`;
        assert.ok(await run(`return ${focused}`));
        assert.ok(await run(`return [...document.querySelectorAll('dialog:modal img, dialog:modal button, dialog:modal .caption')]
          .every(el => { const r = el.getBoundingClientRect();
            return r.width && r.height && r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight;
          })`));
        await run('document.querySelector("#msg").focus()');
        for (const keys of [[tab], [shift, tab], [ctrl, 'k']]) {
          await press(...keys);
          assert.ok(await run(`return ${focused} && !previewStore.paletteOpen`));
        }
        await press(close);
        await waitFor('!document.querySelector("dialog[open]") && document.activeElement === thumb');
        assert.equal(await run('return __journey.sent.length'), 0);
      }

      // Pulsa sobre Enviar por coordenadas, sin dirigir el clic al elemento inerte.
      await run(`const input = document.querySelector('#msg');
        input.value = 'Borrador de prueba';
        input.dispatchEvent(new Event('input', { bubbles: true }))`);
      await waitFor(`document.querySelector('#msg').form.querySelector('button[type="submit"]:enabled')`);
      const point = await run(`const send = document.querySelector('#msg').form.querySelector('button[type="submit"]');
        const rect = send.getBoundingClientRect();
        const x = Math.floor(rect.left + rect.width / 2);
        const y = Math.floor(rect.top + rect.height / 2);
        return send.contains(document.elementFromPoint(x, y)) ? { x, y } : null`);
      assert.ok(point, `Enviar debe estar accesible antes de ampliar a ${width} px`);
      await press(enter);
      await waitFor('document.querySelector("dialog:modal")');
      await command('/actions', { actions: [{
        type: 'pointer', id: 'raton', parameters: { pointerType: 'mouse' }, actions: [
          { type: 'pointerMove', origin: 'viewport', x: point.x, y: point.y },
          { type: 'pointerDown', button: 0 },
          { type: 'pointerUp', button: 0 },
        ],
      }] });
      await waitFor('!document.querySelector("dialog[open]") && document.activeElement === thumb');
      assert.equal(await run('return __journey.sent.length'), 0);
      assert.equal(await run('return document.querySelector("#msg").value'), 'Borrador de prueba');
    }
  } finally {
    await request(`/${sessionId}`);
  }
});
