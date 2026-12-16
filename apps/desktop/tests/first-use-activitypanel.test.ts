import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// Mismo panel compacto y mismo canal durante todos los cambios de compañero.
async function checkActivity({ mount, tick, ActivityPanel, api, store }) {
  const panel = document.querySelector('main');
  store.connection = { state: 'connected', socket: '' };
  store.bots = [{ id: 'a', name: 'Luna' }, { id: 'b', name: 'Sol' }];
  const reads = [];
  api.botTimeline = id => new Promise((resolve, reject) => {
    reads.push({ id, send: entries => resolve({ entries }), reject });
  });
  const turn = (bot_id, id, kind) => {
    const base = { bot_id, turn_id: 'turn-' + id, ts_ms: Date.now() };
    return [
      { ...base, id, kind: 'message', channel_id: 'general', author: { kind: 'human' }, text: 'Hola' },
      { ...base, id: id + 1, kind, state: 'thinking' },
    ];
  };
  function check(selector, expected) {
    const el = panel.querySelector(selector);
    if (!el?.innerText.includes(expected) || !el.offsetHeight || panel.scrollWidth > panel.clientWidth) {
      throw Error('Se esperaba ' + expected + ' en ' + selector + ', se vio ' + panel.innerText);
    }
  }
  async function loading(id) {
    await tick();
    const read = reads.shift();
    if (read?.id !== id || panel.querySelector('ul, [role=alert]')) throw Error('Lectura incorrecta para ' + id);
    check('[role=status]', 'Cargando actividad');
    return read;
  }
  // Espera también al finally de la lectura.
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  store.current = 'a';
  mount(ActivityPanel, { target: panel, props: {
    get target() { return { kind: 'bot', id: store.current }; },
    compactChannel: 'general',
  } });
  (await loading('a')).send(turn('a', 1, 'state'));
  await settle();
  check('[aria-label="Turnos recientes de Luna"]', 'Turno en curso');

  store.current = 'b';
  const late = await loading('b');
  store.current = 'a';
  const current = await loading('a');
  late.send(turn('b', 3, 'cancelled'));
  await settle();
  check('[role=status]', 'Cargando actividad');
  current.send([]);
  await settle();
  check('[role=status]', 'Luna no ha tenido turnos recientes');

  store.current = 'b';
  (await loading('b')).reject(Error('Lectura ficticia'));
  await settle();
  check('[role=alert]', 'No se pudo leer la actividad de Sol');
  check('button', 'Reintentar');
  panel.querySelector('button').click();
  (await loading('b')).send(turn('b', 5, 'cancelled'));
  await settle();
  check('[aria-label="Turnos recientes de Sol"] li:only-child', 'Turno cancelado');
  if (reads.length) throw Error('Lecturas duplicadas');
}

test('Ahora mismo descarta turnos tardíos y reintenta para el compañero visible', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'activity-compact-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const bundle = await build({
    logLevel: 'error',
    plugins: [{
      name: 'activity-panel-test',
      load: id => id === import.meta.filename ? `
        export { mount, tick } from 'svelte';
        export { default as ActivityPanel } from '/src/lib/ActivityPanel.svelte';
        export { api } from '/src/lib/api.ts';
        export { store } from '/src/lib/store.svelte.ts';
      ` : null,
    }],
    build: {
      write: false, target: 'esnext',
      lib: { entry: import.meta.filename, name: 'ActivityTest', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const { output } = Array.isArray(bundle) ? bundle[0] : bundle;
  await writeFile(join(dir, 'panel.css'), output.find(a => a.fileName.endsWith('.css')).source);
  await writeFile(join(dir, 'panel.js'), output.find(a => a.type === 'chunk').code + `
    (${checkActivity})(ActivityTest).then(() => parent.document.title = 'OK ' + innerWidth,
      error => parent.document.title = String(error));`);
  for (const width of [480, 1280]) {
    await t.test(width + ' px', async t => {
      const page = join(dir, 'index.html');
      await writeFile(page, `<!doctype html><meta charset="utf-8">
        <iframe width="${width}" height="800" srcdoc='<link rel="stylesheet" href="panel.css">
          <main></main><script src="panel.js"></script>'></iframe>`);
      const run = spawnSync('chromium', [
        '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
        '--virtual-time-budget=3000', '--user-data-dir=' + join(dir, 'profile'), pathToFileURL(page).href,
      ], { encoding: 'utf8', timeout: 30000 });
      if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
        return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
      }
      assert.equal(run.status, 0, run.stderr);
      assert.equal(run.stdout.match(/<title>(.*?)<\/title>/s)?.[1], 'OK ' + width);
    });
  }
});
