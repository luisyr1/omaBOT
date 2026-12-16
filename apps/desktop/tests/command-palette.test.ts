// Desde apps/desktop: node --test tests/command-palette.test.ts (o JSDOM=1 sin geometría).
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// App conserva el atajo global y monta/desmonta la paleta. Las vistas de destino son dobles.
const entry = `
  import { mount, tick } from 'svelte';
  import App from '../src/App.svelte';
  import { store } from '../src/lib/store.svelte';
  import { api } from '../src/lib/api';
  import '../src/app.css';

  export async function check(layout = true) {
    let scrolled;
    if (!layout) Element.prototype.scrollIntoView = function () { scrolled = this; };
    const front = { id: 'principal', name: 'Coordi', engine: 'default', is_front: true };
    const writer = { id: 'autor', name: 'Redactor', channel_id: 'directo', is_front: false };
    store.start = async () => {};
    store.status = { onboarding_bot_id: front.id };
    store.bots = [front];
    store.connection = { state: 'connected', socket: '' };
    store.channels = [{ id: 'general', name: 'general' }];
    store.loadHistory = async () => {};
    api.listRoutines = async () => [];
    api.search = async () => ({ hits: [], took_ms: 1 });
    mount(App, { target: document.body });
    const expect = (ok, message) => { if (!ok) throw Error(message); };
    const input = () => document.querySelector('[role=combobox]');
    const list = () => document.querySelector('#palette-list');
    const settle = () => new Promise(resolve => setTimeout(resolve, 0));
    async function key(key, ctrlKey = false) {
      const event = new KeyboardEvent('keydown', { key, ctrlKey, bubbles: true, cancelable: true });
      document.activeElement.dispatchEvent(event);
      expect(event.defaultPrevented, 'No se atendió ' + key);
      await settle();
    }
    async function type(value) {
      input().value = value;
      input().dispatchEvent(new Event('input', { bubbles: true }));
      await tick();
    }
    function active(text) {
      expect(input() && document.activeElement === input(), 'Foco fuera del buscador');
      const row = list().querySelector('[aria-selected=true]');
      expect(row?.textContent.includes(text) && input().getAttribute('aria-activedescendant') === row.id,
        'Opción esperada: ' + text + ', seleccionada: ' + row?.textContent);
      if (!layout) {
        expect(scrolled === row, 'No se pidió mostrar la opción: ' + text);
      } else {
        const box = list().getBoundingClientRect(), rect = row.getBoundingClientRect();
        expect(rect.height > 0 && rect.top >= box.top - 1 && rect.bottom <= box.bottom + 1 &&
          box.left >= 0 && box.right <= innerWidth && box.top >= 0 && box.bottom <= innerHeight &&
          list().scrollWidth <= list().clientWidth + 1, 'Opción fuera de la lista: ' + text);
      }
    }
    await settle();
    const trigger = document.querySelector('.main-content > button');
    trigger.focus();
    await key('k', true);
    active('Coordi');
    await key('ArrowUp');
    await key('Escape');
    expect(!input() && document.activeElement === trigger, 'Escape no devolvió el foco');
    await key('k', true);
    await type('Bots y permisos');
    active('Preparar el equipo');
    await key('Enter');
    expect(!input() && store.view.kind === 'team', 'Destino incorrecto para el equipo');
    store.bots = [front, writer];
    store.channels.push({ id: 'directo', name: 'redactor', bot_id: writer.id });
    await key('k', true);
    await type('Bots y permisos');
    active('Preparar el equipo');
    await type('');
    active('Coordi');
    await key('ArrowDown');
    active('Redactor');
    await key('Enter');
    expect(!input() && store.view.kind === 'chat' && store.current === 'redactor', 'Chat incorrecto');

    const routines = Promise.withResolvers();
    api.listRoutines = () => routines.promise;
    await key('k', true);
    async function search(query, reply) {
      const started = Promise.withResolvers();
      api.search = q => { started.resolve(q); return reply(); };
      await type(query);
      expect(!input().hasAttribute('aria-activedescendant'), 'Queda una opción anterior');
      await key('Enter');
      expect(input() && store.view.kind === 'chat', 'Intro abrió un resultado obsoleto');
      expect(await started.promise === query, 'Consulta inesperada');
      await settle();
    }
    await search('informe previo', async () => ({
      hits: [{ kind: 'task', task_id: 'previa', title: 'Anterior', snippet: [], created_at_ms: 0 }], took_ms: 1,
    }));
    active('Anterior');
    await search('informe vacío', async () => ({ hits: [], took_ms: 1 }));
    expect(list().textContent.includes('Nada en las conversaciones'), 'Falta el estado vacío');
    await key('Enter');
    await search('informe roto', async () => { throw Error('fallo simulado'); });
    expect(list().textContent.includes('fallo simulado'), 'Falta el error');
    await key('Enter');
    await search('informe final', async () => ({
      hits: Array.from({ length: 12 }, (_, i) => ({
        kind: 'task', task_id: 't-' + i, title: 'Entrega ' + i,
        snippet: [{ text: 'Informe final', hit: true }], created_at_ms: 0,
      })), took_ms: 1,
    }));
    active('Entrega 0');
    await key('p', true);
    active('Entrega 11');
    // Las rutinas llegan después y se intercalan antes de las tareas.
    routines.resolve([{ id: 'r', name: 'Informe final', bot_id: writer.id, enabled: true }]);
    await settle();
    active('Entrega 11');
    await key('n', true);
    active('Redactor');
    await key('ArrowDown');
    active('Entrega 0');
    await key('Enter');
    expect(!input() && store.view.kind === 'tasks' && store.view.taskId === 't-0', 'Tarea incorrecta');
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'palette-test', enforce: 'pre',
    load(id) {
      if (id.endsWith('/tests/command-palette.test.ts')) return entry;
      if (/\/(Sidebar|UpdateNotice|Chat|Onboarding|SettingsView|TasksView|RightPanel|InboxView|SkillView|RoutinesView|ShortcutsHelp)\.svelte$/.test(id))
        return '<button>Vista de prueba</button>';
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/command-palette.test.ts', formats: ['iife'], name: 'Palette' },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;

for (const width of [480, 1280]) {
  test(`Ctrl+K, primer equipo y resultado a ${width} px`, { timeout: 30000 }, async t => {
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body></body>', {
        url: 'https://prueba.invalid/', runScripts: 'outside-only', pretendToBeVisual: true,
      });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;
      dom.window.matchMedia = (q: string) => ({ matches: width <= parseInt(q.split(':')[1]), addEventListener() {} });
      await dom.window.eval(script + '\nPalette.check(false)');
      return;
    }
    const dir = await mkdtemp(join(tmpdir(), 'palette-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, 'palette.js'), script);
    const page = join(dir, 'index.html');
    const frame = `<!doctype html><style>${css}</style><body><script src="palette.js"></script>
      <script>Palette.check().then(() => parent.document.title = 'ok ' + innerWidth,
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
