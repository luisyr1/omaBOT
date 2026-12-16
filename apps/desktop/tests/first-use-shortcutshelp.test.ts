import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// Desde apps/desktop: JSDOM=1 NODE_PATH=/tmp/omabot-750-dom/node_modules node --test tests/first-use-shortcutshelp.test.ts
// Escape se envía con KeyboardEvent sintético; no prueba teclado nativo ni lector de pantalla. JSDOM no calcula geometría: 480 y 1280 son anchos nominales.
// Monta solo la hoja real. El doble de la app la desmonta cuando se cierra.
const entry = `
  import { mount, tick, unmount } from 'svelte';
  import Help from '/src/lib/ShortcutsHelp.svelte';
  import { store } from './store.svelte';
  import '/src/app.css';

  const message = 'Resume la\\nreunión';

  async function checkClose(draft, method) {
    store.helpOpen = true;
    draft.focus();
    draft.setSelectionRange(2, 12, 'backward');
    const help = mount(Help, { target: document.body });
    await tick();
    const dialog = document.querySelector('[role="dialog"]');
    const close = dialog.querySelector('button[aria-label="Cerrar"]');
    if (document.activeElement !== close) throw Error('La ayuda no recibe el foco');
    if (dialog.scrollWidth > dialog.clientWidth) throw Error('Desbordamiento horizontal');
    const hint = document.getElementById(dialog.getAttribute('aria-describedby'))?.textContent;
    const rows = new Map([...dialog.querySelectorAll('dt')].map(dt =>
      [dt.textContent, dt.nextElementSibling.textContent]));
    if (!rows.get('Ctrl+K')?.includes('Paleta') || !rows.get('Enter')?.includes('Enviar') ||
        !rows.get('Enter')?.includes('Mayús+Enter: salto de línea')) throw Error('Faltan atajos del primer encargo');
    if (method === 'Escape') {
      const escape = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
      if (escape.isTrusted) throw Error('Se esperaba un evento de teclado simulado');
      close.dispatchEvent(escape);
      if (!escape.defaultPrevented) throw Error('La ayuda no consume Escape');
    } else {
      close.click();
    }
    if (store.helpOpen) throw Error(method + ' no cierra la ayuda');
    await unmount(help);
    await tick();
    if (document.activeElement !== draft || draft.value !== message)
      throw Error(method + ' no devuelve el foco al borrador intacto');
    if (draft.selectionStart !== 2 || draft.selectionEnd !== 12 || draft.selectionDirection !== 'backward')
      throw Error(method + ' altera la selección del borrador');
    if (!hint?.includes('Esc para seguir escribiendo')) throw Error('Falta la pista de regreso');
  }

  export async function check() {
    const draft = document.body.appendChild(document.createElement('textarea'));
    draft.id = 'msg';
    draft.value = message;
    await checkClose(draft, 'Escape');
    // Segunda apertura consecutiva: también debe devolver foco y selección tras Escape.
    await checkClose(draft, 'Escape');
    await checkClose(draft, 'Cerrar');

    // Al cambiar directamente de diálogo, el buscador debe conservar el foco.
    store.helpOpen = true;
    const reopened = mount(Help, { target: document.body });
    await tick();
    const search = document.body.appendChild(document.createElement('input'));
    search.focus();
    await unmount(reopened);
    await tick();
    if (document.activeElement !== search) throw Error('La ayuda roba el foco al buscador');
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'shortcuts-test',
    enforce: 'pre',
    resolveId(id) {
      if (id.endsWith('/shortcuts-test') || id === 'shortcuts-test') return 'shortcuts-test';
      if (id === './store.svelte') return 'shortcuts-store.js';
    },
    load(id) {
      if (id === 'shortcuts-test') return entry;
      if (id === 'shortcuts-store.js') return 'export const store = { helpOpen: true }';
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'shortcuts-test', name: 'Shortcuts', formats: ['iife'] },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))!.source;

for (const width of [480, 1280]) {
  test(`Dos aperturas sucesivas cerradas con Escape simulado conservan foco y borrador a ${width} px`, async t => {
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body>', { runScripts: 'outside-only' });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;
      dom.window.eval(script + '\nwindow.help = Shortcuts');
      await dom.window.help.check();
      return;
    }
    const dir = await mkdtemp(join(tmpdir(), 'omabot-atajos-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, 'test.js'), script);
    const frame = `<!doctype html><style>${css}</style><body><script src="test.js"></script>
      <script>Shortcuts.check().then(() => parent.document.title = 'ok ' + innerWidth,
        error => parent.document.title = String(error));</script>`;
    const page = join(dir, 'index.html');
    await writeFile(page, `<!doctype html><meta charset="utf-8">
      <iframe width="${width}" height="800" srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`);
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
    ], { encoding: 'utf8', timeout: 30000 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted')))
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'ok ' + width);
  });
}
