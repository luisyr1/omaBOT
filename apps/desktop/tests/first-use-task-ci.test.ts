import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

async function checkCi({ mount, TaskCi, api, store }) {
  const panel = document.querySelector('main');
  const reads = [];
  api.mergeReadiness = id => new Promise((resolve, reject) => {
    reads.push({ id, resolve, reject });
  });
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  async function check(text, count) {
    await settle();
    const status = panel.querySelector('[role=status]');
    if (reads.length !== count || !status?.textContent.includes(text) || panel.scrollWidth > panel.clientWidth) {
      throw Error('Se esperaba ' + text + ', se vio ' + panel.textContent + ' con ' + reads.length + ' consultas');
    }
  }
  const reply = (head_sha, ci = 'success') => ({ task_id: 'a', pr_number: 4, head_sha, ci });
  const connect = () => { store.connection = { state: 'connected', socket: '' }; };
  connect();
  store.tasks = [{ id: 'a' }];
  const task = store.tasks[0];
  mount(TaskCi, { target: panel, props: { task } });
  await settle();
  if (panel.textContent.trim() || reads.length) throw Error('Indicador sin PR');
  task.pr_number = 4;
  await check('Esperando la versión del PR', 0);
  task.head_sha = 'aaa';
  await check('Consultando controles', 1);
  task.head_sha = 'bbb';
  await check('Consultando controles', 1);
  reads[0].resolve(reply('aaa'));
  await check('Consultando controles', 2);
  reads[1].resolve(reply('aaa'));
  await check('Sin datos para esta versión', 2);
  if (!panel.querySelector('button')) throw Error('Falta el reintento sin datos');

  store.mergeVersion.a = 1;
  await check('Consultando controles', 3);
  reads[2].reject(Error('Fallo simulado'));
  await check('No se pudieron consultar los controles', 3);
  const retry = panel.querySelector('button');
  if (retry?.textContent.trim() !== 'Reintentar') throw Error('Falta el reintento');
  retry.click();
  await check('Consultando controles', 4);
  store.connection = { state: 'disconnected' };
  await check('Sin conexión', 4);
  reads[3].resolve(reply('bbb'));
  await check('Sin conexión', 4);
  connect();
  await check('Consultando controles', 5);
  reads[4].resolve(reply('bbb', 'pending'));
  await check('Pendiente', 5);
  store.mergeVersion.a = 2;
  await check('Consultando controles', 6);
  reads[5].resolve(reply('bbb'));
  await check('Comprobaciones · En verde', 6);
  task.head_sha = 'ccc';
  await check('Consultando controles', 7);
  reads[6].resolve(reply('ccc', 'no_checks'));
  await check('Sin comprobaciones', 7);
  store.mergeVersion.a = 3;
  await check('Consultando controles', 8);
  reads[7].resolve(reply('ccc', 'failure'));
  await check('En rojo', 8);
  if (panel.querySelector('button')) throw Error('Un control en rojo no es un error de consulta');

  store.mergeVersion.a = 4;
  await check('Consultando controles', 9);
  // Ambas transiciones ocurren antes de que Svelte renderice.
  store.connection = { state: 'disconnected' };
  connect();
  await check('Consultando controles', 9);
  // Otra reconexión sustituye la lectura en cola sin lanzar una en paralelo.
  store.connection = { state: 'disconnected' };
  connect();
  await check('Consultando controles', 9);
  reads[8].resolve(reply('ccc'));
  await check('Consultando controles', 10);
  reads[9].resolve(reply('ccc', 'pending'));
  await check('Pendiente', 10);
}

test('Controles del PR con lecturas en cola, cambio de cabecera y reconexión', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'task-ci-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const bundle = await build({
    logLevel: 'error',
    plugins: [{
      name: 'task-ci-test',
      load: id => id === import.meta.filename ? `
        import '/src/app.css';
        export { mount } from 'svelte';
        export { default as TaskCi } from '/src/lib/TaskCi.svelte';
        export { api } from '/src/lib/api.ts';
        export { store } from '/src/lib/store.svelte.ts';
      ` : null,
    }],
    build: {
      write: false, target: 'esnext',
      lib: { entry: import.meta.filename, name: 'CiTest', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const { output } = Array.isArray(bundle) ? bundle[0] : bundle;
  await writeFile(join(dir, 'panel.css'), output.find(a => a.fileName.endsWith('.css')).source);
  await writeFile(join(dir, 'panel.js'), output.find(a => a.type === 'chunk').code + `
    (${checkCi})(CiTest).then(() => parent.document.title = 'OK ' + innerWidth,
      error => parent.document.title = String(error));`);
  for (const width of [480, 1280]) {
    await t.test(width + ' px', async t => {
      const page = join(dir, 'index.html');
      await writeFile(page, `<!doctype html><meta charset="utf-8">
        <iframe width="${width}" height="800" srcdoc='<link rel="stylesheet" href="panel.css">
          <main style="display:flex;flex-direction:column;max-width:132px"></main><script src="panel.js"></script>'></iframe>`);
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
