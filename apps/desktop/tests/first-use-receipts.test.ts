import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

async function exercise({ mount, tick, Panel, store, api }) {
  const reads = [];
  api.listReceipts = before => new Promise((resolve, reject) => reads.push({ before, resolve, reject }));
  const head = { seq: 3, hash: 'a'.repeat(64) };
  const page = (...numbers) => ({
    head, receipts: numbers.map(seq => ({
      content: { seq, action: 'pr', outcome: 'ok', at_ms: 0 },
      hash: head.hash, previous_hash: 'b'.repeat(64),
    })),
  });
  api.verifyReceipts = async () => ({ head, checked: head.seq, problem: null });
  const connect = async state => {
    store.connection = { state, socket: '' };
    await tick();
  };
  await connect('connected');
  mount(Panel, { target: document.body });
  await tick();
  const check = (ok, message) => {
    if (!ok) throw Error(message + ' — ' + document.body.textContent);
    if (document.body.scrollWidth > innerWidth) throw Error('Desbordamiento');
  };
  const has = text => document.body.textContent.includes(text);
  const primary = document.querySelector('button');
  const verify = document.querySelector('.buttons button:last-child');
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  // Los eventos sintéticos no activan el botón por defecto. Simulamos esa activación.
  async function enter(button) {
    button.focus();
    check(document.activeElement === button && button.tabIndex === 0, 'Botón inaccesible');
    if (button.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }))) {
      button.click();
    }
    await settle();
  }

  check(!reads.length && !has('No hay recibos') && has('Pulsa «Cargar recibos»'), 'Inicio');
  await enter(primary);
  check(has('Consultando') && !has('No hay recibos'), 'Espera');
  primary.click();
  check(reads.length === 1, 'Consulta duplicada');
  reads.shift().reject(Error('detalle ficticio'));
  await settle();
  check(document.querySelector('[role=alert]') && !has('detalle ficticio') && !has('No hay recibos')
    && document.activeElement === primary, 'Error y foco');
  await enter(primary);
  reads.shift().resolve({ head: { seq: 0, hash: '' }, receipts: [] });
  await settle();
  check(has('No hay recibos') && !document.querySelector('[role=alert]'), 'Lista vacía');
  await enter(primary);
  check(!has('No hay recibos'), 'Vacío anterior');
  reads.shift().resolve(page(3));
  await settle();
  document.querySelector('details').open = true;
  const more = document.querySelector('section > button');
  await enter(more);
  reads.shift().reject(Error('detalle ficticio'));
  await settle();
  check(has('No se pudieron consultar') && has('#3') && !has('detalle ficticio')
    && document.activeElement === more, 'Error al paginar');
  await enter(more);
  const older = reads.shift();
  check(older.before === 3, 'Cursor');
  older.resolve(page(2, 1));
  await settle();
  check(document.querySelectorAll('details').length === 3 && !has('Cargar anteriores'), 'Última página');
  check(document.activeElement === document.querySelectorAll('summary')[1], 'Foco en el primer recibo añadido');
  await enter(primary);
  reads.shift().resolve(page(3));
  await settle();
  const next = document.querySelector('section > button');
  await enter(next);
  reads.shift().resolve(page(2));
  await settle();
  check(document.activeElement === next, 'Foco al quedar más páginas');
  await enter(next);
  verify.focus();
  reads.shift().resolve(page(1));
  await settle();
  check(has('#1') && document.activeElement === verify, 'Respeta el cambio de foco');
  await enter(verify);
  check(has('Cadena íntegra'), 'Verificación');
  await enter(primary);
  check(!has('Cadena íntegra'), 'Verificación anterior');
  const late = reads.shift();
  await connect('disconnected');
  check(has('Sin conexión') && primary.disabled && verify.disabled, 'Desconexión');
  await connect('connected');
  check(!reads.length && !has('Sin conexión') && !has('No hay recibos'), 'Reconexión');
  await enter(primary);
  late.resolve(page(2));
  await settle();
  check(has('Consultando') && !document.querySelector('details'), 'Respuesta tardía');
  reads.shift().resolve({ ...page(1), head: { seq: 1, hash: 'b' } });
  await settle();
  check(has('#1') && !has('#2'), 'Lista actual');
  await enter(verify);
  check(!has('Cadena íntegra') && has('La cadena ha cambiado'), 'Cabecera distinta');

  let finishVerification;
  api.verifyReceipts = () => new Promise(resolve => { finishVerification = resolve; });
  await enter(verify);
  check(has('Verificando'), 'Verificación pendiente');
  await connect('disconnected');
  await connect('connected');
  finishVerification({ head, checked: head.seq, problem: null });
  await settle();
  check(has('Pulsa «Cargar recibos»') && !has('Cadena íntegra') && !has('Verificando'), 'Verificación tardía');
}

const root = await mkdtemp(join(tmpdir(), 'receipts-'));
after(() => rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }));
const bundle = await build({
  cacheDir: join(root, 'vite'),
  logLevel: 'error',
  plugins: [{
    name: 'receipts-test',
    load: id => id === import.meta.filename ? `
      export { mount, tick } from 'svelte';
      export { default as Panel } from '/src/lib/ReceiptsPanel.svelte';
      export { api } from '/src/lib/api.ts';
      export { store } from '/src/lib/store.svelte.ts';
    ` : null,
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: import.meta.filename, name: 'ReceiptTest', formats: ['iife'] },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;
const code = output.find(item => item.type === 'chunk')!.code;

for (const width of [480, 1280]) {
  test(`Consulta y recuperación de recibos a ${width} px`, async t => {
    const script = code + `\n(${exercise})(ReceiptTest)`;
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body></body>', {
        url: 'https://prueba.invalid/', runScripts: 'outside-only', pretendToBeVisual: true,
      });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;

      await dom.window.eval(script);
      return;
    }
    const dir = await mkdtemp(join(root, 'page-'));
    await writeFile(join(dir, 'test.js'), script + `.then(() => parent.document.title = 'ok ' + innerWidth,
      error => parent.document.title = String(error));`);
    const page = join(dir, 'index.html');
    await writeFile(page, `<!doctype html><meta charset="utf-8">
      <iframe width="${width}" height="800" srcdoc='<style>${css}</style><body><script src="test.js"></script>'></iframe>`);
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
    ], { encoding: 'utf8', timeout: 30000 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    }
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'ok ' + width);
  });
}
