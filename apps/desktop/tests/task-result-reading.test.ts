import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// Se ejecuta en el navegador, con dos informes ya recibidos y sin conexión.
async function checkReading({ mount, tick, TasksView, store, mockIPC }) {
  mockIPC(() => ({ plugins: [], goal: null, entries: [] }));
  const summary = [
    'if listo:', '    preparar("a  b")', '/datos/' + 'ruta'.repeat(60) + '/fin.ts',
    'https://ejemplo.invalid/' + 'enlace'.repeat(40), 'Línea de prueba\n'.repeat(60) + 'FIN',
  ].join('\n');
  const next = '    revisar  la entrega\n'.repeat(20) + 'FIN';
  store.taskLoadState = 'ready';
  store.bots = [{ id: 'bot', name: 'Lupa', is_front: true, engine: 'fake', mascot_seed: 1 }];
  store.tasks = ['actas', 'notas'].map(id => ({
    id, title: id, state: 'pr_open', pr_number: 1, created_at_ms: 1, updated_at_ms: 2,
  }));
  for (const { id } of store.tasks) {
    store.taskDispatches[id] = [{
      id, task_id: id, bot_id: 'bot', attempt: 1, state: 'done', summary: id + '\n' + summary, next,
    }];
  }
  store.openTasks({ taskId: 'actas' });
  mount(TasksView, { target: document.body, props: {
    get taskId() { return store.view.taskId; }, botId: null,
  } });
  await tick();
  const find = selector => document.querySelector(selector);
  for (const id of ['actas', 'notas', 'actas']) {
    find('#task-title-' + id).click();
    await tick();
    const aside = find('.tasks aside');
    const [report, step] = aside.querySelectorAll('.rtext');
    if (report.innerText !== id + '\n' + summary || !step.innerText.endsWith(next)) {
      throw Error('Se pierde texto o sangría en ' + id);
    }
    if (aside.scrollTop || report.scrollTop || step.scrollTop) throw Error('Desplazamiento heredado');
    for (const node of [report, step]) {
      if (node.scrollWidth > node.clientWidth || !node.clientHeight) throw Error('Texto recortado');
      node.scrollTop = node.scrollHeight;
      node.scrollIntoView({ block: 'end' });
      const end = document.createRange();
      end.selectNodeContents(node);
      end.setStart(node.firstChild, node.textContent.length - 3);
      const { bottom } = end.getBoundingClientRect();
      if (bottom > Math.min(innerHeight, node.getBoundingClientRect().bottom) + 1) {
        throw Error('No se alcanza el final del texto');
      }
    }
    const tab = find('.tabs button:last-child');
    tab.click();
    await tick();
    if (aside.scrollHeight > aside.clientHeight && getComputedStyle(aside).overflowY === 'hidden') {
      throw Error('No se puede bajar hasta las pestañas');
    }
    for (const node of [find('.result button'), tab, find('.merge')]) {
      node.scrollIntoView({ block: 'center' });
      const { left, top, width, height } = node.getBoundingClientRect();
      if (!node.contains(document.elementFromPoint(left + width / 2, top + height / 2))) {
        throw Error('Control inaccesible en ' + id);
      }
    }
  }
}

test('Resultado conserva el código y permite leer y cambiar de tarea', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'resultado-lectura-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const bundle = await build({
    logLevel: 'error',
    plugins: [{
      name: 'task-result-reading',
      load: id => id === import.meta.filename ? `
        import '/src/app.css';
        export { mount, tick } from 'svelte';
        export { mockIPC } from '@tauri-apps/api/mocks';
        export { store } from '/src/lib/store.svelte.ts';
        export { default as TasksView } from '/src/lib/TasksView.svelte';
      ` : null,
    }],
    build: {
      write: false, target: 'esnext',
      lib: { entry: import.meta.filename, name: 'Reading', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  const css = output.find(item => item.fileName.endsWith('.css'))!.source;
  await writeFile(join(dir, 'test.js'), output.find(item => item.type === 'chunk')!.code);
  const frame = `<!doctype html>
    <style>${css} body { display: grid; grid-template-rows: minmax(0, 1fr); }</style>
    <body><script src="test.js"></script><script>
      (${checkReading})(Reading).then(() => parent.document.title = 'ok ' + innerWidth,
        error => parent.document.title = String(error));
    </script>`;
  for (const width of [480, 1280]) {
    // Chromium puede ampliar la ventana a 500 px. El marco fija el ancho de la vista.
    const page = join(dir, 'index.html');
    await writeFile(page, `<!doctype html><meta charset="utf-8"><style>body{margin:0}iframe{border:0}</style>
      <iframe width="${width}" height="800" srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`);
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, `--window-size=${width},800`,
      pathToFileURL(page).href,
    ], { encoding: 'utf8', timeout: 30000 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    }
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'ok ' + width);
  }
});
