// Desde apps/desktop: node --test tests/first-use-palette.test.ts (o JSDOM=1 sin geometría).
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// Solo la paleta. La conexión y las respuestas del puente se controlan desde la prueba.
const entry = `
  import { mount, tick } from 'svelte';
  import Palette from '../src/lib/CommandPalette.svelte';
  import { store } from '../src/lib/store.svelte';
  import { api } from '../src/lib/api';
  import '../src/app.css';

  export async function check(layout, disconnectOnRetry) {
    if (!layout) Element.prototype.scrollIntoView = () => {};
    const calls = [];
    api.listRoutines = async () => [];
    api.search = query => {
      const reply = Promise.withResolvers();
      calls.push({ query, ...reply });
      return reply.promise;
    };
    store.paletteOpen = true;
    store.connection.state = 'disconnected';
    mount(Palette, { target: document.body });
    await tick();
    const input = document.querySelector('[role=combobox]');
    const list = document.querySelector('#palette-list');
    const query = 'encargo azafrán';
    const waitForCalls = async count => {
      for (let i = 0; i < 100 && calls.length < count; i++)
        await new Promise(resolve => setTimeout(resolve, 10));
      expect(calls.length >= count, 'No se inició la consulta ' + count);
    };
    const expect = (ok, message) => { if (!ok) throw Error(message); };
    async function type(value) {
      input.value = value;
      input.dispatchEvent(new Event('input', { bubbles: true }));
      await tick();
    }
    async function key(key) {
      document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }));
      await tick();
    }
    function checkState(text) {
      expect(document.activeElement === input && input.value === query, 'Se perdió el foco o el texto');
      expect(list.textContent.includes(text), 'Se esperaba ' + text + ', aparece ' + list.textContent);
      expect(!input.hasAttribute('aria-activedescendant'), 'Queda una selección obsoleta');
      if (text !== 'Nada en las conversaciones')
        expect(!list.textContent.includes('Nada en las conversaciones'), 'Vacío prematuro');
      if (layout) expect(list.scrollWidth <= list.clientWidth + 1, 'Desbordamiento horizontal');
    }
    await type(query);
    await new Promise(resolve => setTimeout(resolve, 200));
    expect(!calls.length, 'Consulta sin conexión');
    checkState('Sin conexión');
    store.connection.state = 'connected';
    await waitForCalls(1);
    checkState('buscando');
    expect(calls.length === 1 && calls[0].query === query, 'No se recuperó la consulta');
    calls[0].reject(Error('fallo simulado'));
    await tick();
    checkState('fallo simulado');
    const retry = [...document.querySelectorAll('button')].find(b => b.textContent.includes('Reintentar'));
    expect(retry, 'Falta el reintento');
    retry.focus();
    if (disconnectOnRetry) {
      expect(document.activeElement === retry, 'Reintentar no recibió el foco');
      const opened = [];
      store.openTasks = ({ taskId }) => opened.push(taskId);
      store.connection.state = 'disconnected';
      await tick();
      checkState('Sin conexión');
      store.connection.state = 'connected';
      await waitForCalls(2);
      checkState('buscando');
      expect(calls.length === 2 && calls[1].query === query, 'Consulta perdida al reconectar');
      const hit = { kind: 'task', task_id: 'vigente', snippet: [], created_at_ms: 0 };
      calls[1].resolve({ hits: [hit], took_ms: 1 });
      await tick();
      expect(document.activeElement === input && input.value === query, 'Se perdió el foco o el texto al reconectar');
      await key('Enter');
      expect(!store.paletteOpen && opened.length === 1 && opened[0] === 'vigente',
        'Intro debe abrir solo una vez la tarea vigente');
      return;
    }
    retry.click();
    await waitForCalls(2);
    checkState('buscando');
    expect(calls.length === 2 && calls[1].query === query, 'Reintento incorrecto');
    store.connection.state = 'disconnected';
    await tick();
    store.connection.state = 'connected';
    await waitForCalls(3);
    const task = { kind: 'task', task_id: 'vieja', snippet: [], created_at_ms: 0 };
    calls[1].resolve({ hits: [task], took_ms: 1 });
    await tick();
    checkState('buscando');
    await key('Enter');
    expect(store.paletteOpen, 'Intro abrió la tarea obsoleta');
    calls[2].resolve({ hits: [task], took_ms: 1 });
    await tick();
    expect(list.querySelector('.hit[aria-selected=true]'), 'Falta la tarea recuperada');
    store.connection.state = 'disconnected';
    await tick();
    checkState('Sin conexión');
    await key('Enter');
    expect(store.paletteOpen, 'Intro abrió la tarea de la conexión anterior');
    store.connection.state = 'connected';
    await waitForCalls(4);
    calls[3].resolve({ hits: [], took_ms: 0 });
    await tick();
    checkState('Nada en las conversaciones');

    store.connection.state = 'disconnected';
    await type('Atajos de teclado');
    await key('ArrowDown');
    await key('Enter');
    expect(store.helpOpen && !store.paletteOpen, 'No se pudo abrir la ayuda local');
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'palette-test', enforce: 'pre',
    load(id) {
      if (id.endsWith('/tests/first-use-palette.test.ts')) return entry;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/first-use-palette.test.ts', formats: ['iife'], name: 'Palette' },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;

for (const width of [480, 1280]) for (const disconnectOnRetry of [false, true]) {
  const scenario = disconnectOnRetry ? 'Reconecta con Reintentar enfocado' : 'Recupera el primer encargo';
  test(`${scenario} a ${width} px`, { timeout: 30000 }, async t => {
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body></body>', {
        url: 'https://prueba.invalid/', runScripts: 'outside-only', pretendToBeVisual: true,
      });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;
      dom.window.matchMedia = (q: string) => ({ matches: width <= parseInt(q.split(':')[1]), addEventListener() {} });
      await dom.window.eval(script + `\nPalette.check(false, ${disconnectOnRetry})`);
      return;
    }
    const dir = await mkdtemp(join(tmpdir(), 'palette-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, 'palette.js'), script);
    const page = join(dir, 'index.html');
    const frame = `<!doctype html><style>${css}</style><body><script src="palette.js"></script>
      <script>Palette.check(true, ${disconnectOnRetry}).then(() => parent.document.title = 'ok ' + innerWidth,
        error => parent.document.title = String(error));</script>`;
    await writeFile(page, `<!doctype html><meta charset="utf-8">
      <iframe width="${width}" height="800" srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`);
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
    ], { encoding: 'utf8', timeout: 25000, maxBuffer: 8 * 1024 * 1024 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted')))
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'ok ' + width);
  });
}
