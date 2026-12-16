import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import test from 'node:test';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { createServer } from './vite-server.ts';

// La página data: no tiene una base desde la que resolver las fuentes locales.
function inlineFonts(stylesheet: URL) {
  return readFileSync(stylesheet, 'utf8').replace(
    /url\(['"]?([^'")]+\.(woff2?))['"]?\)/g,
    (_, path, format) => {
      const file = path.startsWith('@') ? new URL(import.meta.resolve(path)) : new URL(path, stylesheet);
      return `url(data:font/${format};base64,${readFileSync(file, 'base64')})`;
    },
  );
}

test('Equipo y canales distingue el destino actual del estado de cada compañero', async t => {
  const cacheDir = await mkdtemp(join(tmpdir(), 'omabot-sidebar-'));
  t.after(() => rm(cacheDir, { recursive: true, force: true }));
  const vite = await createServer({
    cacheDir,
    configFile: false,
    plugins: [svelte({ emitCss: false })],
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(() => vite.close());
  const { default: Sidebar } = await vite.ssrLoadModule('/src/lib/Sidebar.svelte');
  const { store } = await vite.ssrLoadModule('/src/lib/store.svelte.ts');
  const { render } = await vite.ssrLoadModule('svelte/server');
  const front = { id: 'f', name: 'Faro', is_front: true, engine: 'fake', mascot_seed: 1 };
  const north = { ...front, id: 'n', is_front: false, name: 'Asistente de documentación Norte', channel_id: 'dm-n' };
  const south = { ...north, id: 's', name: 'Asistente de documentación Sur', channel_id: 'dm-s' };
  store.connection = { state: 'connected', socket: 'simulado' };
  store.bots = [front];
  store.channels = [{ id: 'g', name: 'general' }];

  function rows(current: string) {
    store.current = current;
    const column = render(Sidebar).body.split('aria-label="Equipo y canales"')[1];
    return Array.from(column.matchAll(/<button([^>]*)>(.*?)<\/button>/gs), ([, attrs, body]) => ({
      selected: attrs.includes('aria-current="page"'),
      text: body.replace(/<[^>]*>/g, ''),
    }));
  }
  const selected = (current: string) => rows(current).filter(row => row.selected).map(row => row.text);
  assert.equal(selected('general').length, 1);
  assert.match(selected('general')[0], /Canal general/);

  store.bots = [front, north, south];
  store.states = { n: 'working', s: 'waiting_approval' };
  store.channels.push({ id: 'p', name: 'proyecto' },
    ...[north, south].map(b => ({ id: b.channel_id, name: b.channel_id, bot_id: b.id })));
  assert.equal(selected('proyecto').length, 1);
  assert.match(selected('proyecto')[0], /proyecto/);
  for (const bot of [north, south]) {
    const items = rows(bot.channel_id);
    assert.equal(items.filter(row => row.selected).length, 1);
    assert.ok(items.find(row => row.selected)?.text.includes(bot.name));
    assert.match(items.find(row => row.text.includes(north.name))!.text, /Trabajando/);
    assert.match(items.find(row => row.text.includes(south.name))!.text, /Espera tu decisión/);
  }
  store.pagesChannel = 'p';
  assert.deepEqual(selected('proyecto'), []);

  store.pagesChannel = null;
  store.current = north.channel_id;
  const { head, body } = render(Sidebar);
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const css = [
    ...Array.from(main.matchAll(/import ['"](@fontsource\/[^'"]+\.css)['"]/g),
      ([, path]) => inlineFonts(new URL(import.meta.resolve(path)))),
    inlineFonts(new URL('../src/app.css', import.meta.url)),
  ].join('\n');
  // Los anchos de la barra fija y del menú compacto proceden de App.svelte.
  const html = `<!doctype html><meta charset="utf-8"><style>${css}
    .navigation { width: 344px; height: 100%; }
    @media (max-width: 720px) { .navigation { width: 280px; } }
    </style>${head}<body>${body}`;

  await t.test('Tab muestra el nombre y estado del directo sin seleccionar', { timeout: 30000 }, async t => {
    if (['chromium', 'chromedriver'].some(bin => spawnSync(bin, ['--version']).status !== 0)) {
      return t.skip('Falta Chromium o ChromeDriver');
    }
    const driver = spawn('chromedriver', ['--port=0', '--allowed-ips=127.0.0.1']);
    t.after(() => { driver.kill(); });
    let errors = '';
    driver.stderr.on('data', chunk => { errors += chunk; });
    let port: string | undefined;
    for await (const line of createInterface({ input: driver.stdout })) {
      port = line.match(/started successfully on port (\d+)/)?.[1];
      if (port) break;
    }
    if (!port && errors.includes('Operation not permitted')) return t.skip('El entorno bloquea el puerto local');
    assert.ok(port, errors);
    async function request(route: string, data?: unknown) {
      const response = await fetch(`http://127.0.0.1:${port}/session${route}`, {
        method: data ? 'POST' : 'DELETE',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(data),
      });
      const { value } = await response.json();
      assert.ok(response.ok, value?.message);
      return value;
    }
    const { sessionId } = await request('', {
      capabilities: { alwaysMatch: { 'goog:chromeOptions': {
        args: ['--headless', '--disable-dev-shm-usage', '--disable-background-networking'],
      } } },
    });
    const post = (route: string, data: unknown) => request(`/${sessionId}/${route}`, data);
    const execute = (script: string) => post('execute/sync', { script, args: [] });
    try {
      await post('url', { url: 'data:text/html;charset=utf-8,' + encodeURIComponent(html) });
      assert.equal(await execute(`
        const specs = ['700 12px Nunito', '800 16px Nunito'];
        return Promise.all(specs.map(spec => document.fonts.load(spec)))
          .then(loaded => document.fonts.ready.then(() => loaded.every(faces => faces.length > 0)));
      `), true, 'Nunito debe estar cargada antes de medir la barra');
      for (const width of [480, 1280]) {
        await post('goog/cdp/execute', {
          cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 800, deviceScaleFactor: 1, mobile: false },
        });
        assert.equal(await execute('document.querySelector(".bot.current").focus(); return innerWidth'), width);
        await post('actions', { actions: [{ type: 'key', id: 'keyboard', actions: [
          { type: 'keyDown', value: '\uE004' }, { type: 'keyUp', value: '\uE004' },
        ] }] });
        const result = await execute(`
          const row = document.activeElement;
          const name = row.querySelector('.name');
          const meta = row.querySelector('.meta');
          const fits = el => el.clientWidth > 0 && el.clientHeight > 0 &&
            el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight;
          const visible = row.matches('.bot:focus-visible:not([aria-current])') &&
            parseFloat(getComputedStyle(row).outlineWidth) > 0;
          const fitsBoth = fits(name) && fits(meta);
          // Control negativo: reproducir la elipsis anterior en el nombre largo.
          name.style.whiteSpace = 'nowrap';
          const clipped = !fits(name);
          name.style.removeProperty('white-space');
          return { visible, fitsBoth, clipped, name: name.innerText, status: meta.innerText };
        `);
        assert.equal(result.name, south.name);
        assert.match(result.status, /Espera tu decisión/);
        assert.ok(result.visible && result.fitsBoth && result.clipped, `${width} px: ${JSON.stringify(result)}`);
      }
    } finally {
      await request('/' + sessionId);
    }
  });
});
