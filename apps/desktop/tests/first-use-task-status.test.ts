import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

const CHECK = [480, 1280];

for (const width of CHECK) test(`Primer estado de una tarea: teclado, cambios en vivo y resultado a ${width} px`, async t => {
  if (spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium no está instalado');
    return;
  }

  const bundle = await build({
    logLevel: 'error',
    plugins: [{
      name: 'first-use-task-status',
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
      lib: { entry: import.meta.filename, name: 'Status', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  const dir = await mkdtemp(path.join(tmpdir(), 'primer-estado-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(path.join(dir, 'test.js'), output.find(item => item.type === 'chunk')!.code);
  const css = output.find(item => item.fileName.endsWith('.css'))!.source;
  const frame = `<!doctype html><style>${css} body{height:100vh}</style><body>
    <script src="test.js"></script><script>
    const { mount, tick, mockIPC, store, TasksView } = Status;
    (async () => {
      mockIPC(() => []);
      store.connection = { state: 'connected', socket: 'simulado' };
      store.taskLoadState = 'ready'; store.tasks = [];
      store.bots = [{ id: 'bot-prueba', name: 'Redactor', is_front: true, engine: 'fake', mascot_seed: 1 }];
      store.openTasks({});
      mount(TasksView, { target: document.body, props: {
        get taskId() { return store.view.taskId; }, get botId() { return store.view.botId; },
      } });
      await tick();
      if (innerWidth !== ${width}) throw Error('ancho incorrecto: ' + innerWidth);
      if (!document.querySelector('.empty-state')?.textContent.includes('Encarga un trabajo')) throw Error('falta el vacío confirmado');

      store.connection.state = 'disconnected';
      store.tasks = [{ id: 'tarea-prueba', title: 'Resumir la reunión', state: 'in_progress',
        assigned_bot_id: 'bot-prueba', created_at_ms: 1, updated_at_ms: 2 }];
      store.taskDispatches['tarea-prueba'] = [{ id: 'turno-prueba', task_id: 'tarea-prueba', bot_id: 'bot-prueba',
        attempt: 1, state: 'running', started_at_ms: 2 }];
      await tick();
      const card = () => document.querySelector('#task-title-tarea-prueba')?.closest('article');
      const status = () => card()?.querySelector('.task-status');
      const title = document.querySelector('#task-title-tarea-prueba');
      if (title?.tagName !== 'BUTTON' || title.tabIndex < 0) throw Error('el encargo no es accesible por teclado');
      title.focus();
      if (document.activeElement !== title) throw Error('el foco no alcanza el encargo');
      const liveRegion = () => document.querySelector('.task-announcements');
      if (liveRegion()?.getAttribute('aria-live') !== 'polite' || liveRegion()?.getAttribute('aria-atomic') !== 'false') {
        throw Error('falta una región persistente para los cambios de estado');
      }
      if (!status()?.textContent.includes('en curso') || !card()?.querySelector('.who')?.textContent.includes('Redactor')) {
        throw Error('no se reconoce quién lleva la tarea y su estado en curso');
      }

      // El botón enfocado sigue la misma acción de activación que usa Enter o Espacio.
      title.click();
      await tick();
      if (store.view.kind !== 'tasks' || store.view.taskId !== 'tarea-prueba') throw Error('no se abrió la tarea enfocada');
      const advance = async state => {
        store.taskDispatches['tarea-prueba'] = [{ id: 'turno-prueba', task_id: 'tarea-prueba', bot_id: 'bot-prueba',
          attempt: 1, state, started_at_ms: 2, ended_at_ms: 3,
          ...(state === 'done' ? { summary: 'Acta preparada con acuerdos y responsables.' } : {}) }];
        await tick(); await tick();
        return { status: status()?.textContent.replace(/\\s+/g, ' ').trim(), guidance: status()?.textContent,
          bot: card()?.querySelector('.who')?.textContent.trim(), result: document.querySelector('.result')?.textContent ?? '',
          title: document.querySelector('aside .atitle')?.textContent.trim() ?? '',
          fits: document.querySelector('.board').scrollWidth <= document.querySelector('.board').clientWidth + 1 };
      };
      const settleAnnouncements = async () => {
        await new Promise(resolve => setTimeout(resolve, 0));
        await tick(); await tick();
      };
      const blocked = await advance('blocked');
      if (!blocked.status.includes('espera una decisión') || !blocked.guidance.includes('necesita una decisión') || blocked.bot !== 'Redactor') {
        throw Error('el estado bloqueado no explica la espera y quién lleva la tarea');
      }
      await settleAnnouncements();
      const announcementsBeforeDelivery = liveRegion().querySelectorAll('p').length;
      const delivered = await advance('done');
      if (!delivered.status.includes('informe visto') || !delivered.result.includes('Acta preparada con acuerdos y responsables.')) {
        throw Error('no se muestra el resultado entregado');
      }
      if (delivered.title !== 'Resumir la reunión') throw Error('el resultado perdió el contexto de la tarea');
      if (!delivered.fits) throw Error('el tablero desborda horizontalmente');
      await settleAnnouncements();
      const deliveryAnnouncements = [...liveRegion().querySelectorAll('p')].slice(announcementsBeforeDelivery).map(node => node.textContent);
      if (deliveryAnnouncements.length !== 1 || !deliveryAnnouncements[0].includes('Resumir la reunión')
        || !deliveryAnnouncements[0].includes('informe visto') || deliveryAnnouncements[0].includes('informe por revisar')) {
        throw Error('la entrega debe anunciar una sola vez el estado final «informe visto»');
      }

      // Dos tarjetas comparten bot. El anuncio sobrevive al cambio de columna y el foco solo
      // vuelve a la tarjeta que se trasladó mientras estaba enfocada.
      store.openTasks({});
      store.tasks = [
        { id: 'tarea-a', title: 'Preparar el acta A', state: 'in_progress', assigned_bot_id: 'bot-prueba', created_at_ms: 3, updated_at_ms: 4 },
        { id: 'tarea-z', title: 'Preparar el acta Z', state: 'in_progress', assigned_bot_id: 'bot-prueba', created_at_ms: 5, updated_at_ms: 6 },
      ];
      store.taskDispatches['tarea-a'] = [{ id: 'turno-a', task_id: 'tarea-a', bot_id: 'bot-prueba', attempt: 1, state: 'running', started_at_ms: 4 }];
      store.taskDispatches['tarea-z'] = [{ id: 'turno-z', task_id: 'tarea-z', bot_id: 'bot-prueba', attempt: 1, state: 'running', started_at_ms: 6 }];
      await tick(); await tick(); await settleAnnouncements();
      const titleA = document.querySelector('#task-title-tarea-a');
      titleA?.focus();
      if (document.activeElement !== titleA || store.view.taskId) throw Error('la tarea A debe estar enfocada sin abrirse');
      const setDone = async id => {
        store.taskDispatches[id] = [{ id: 'turno-' + id, task_id: id, bot_id: 'bot-prueba', attempt: 1,
          state: 'done', started_at_ms: 6, ended_at_ms: 7, summary: 'Acta preparada.' }];
        await tick(); await tick();
      };
      await setDone('tarea-z');
      await settleAnnouncements();
      if (document.activeElement?.id !== 'task-title-tarea-a') throw Error('entregar Z debe conservar el foco de A');
      store.taskDispatches['tarea-z'] = [{ id: 'turno-tarea-z', task_id: 'tarea-z', bot_id: 'bot-prueba', attempt: 1,
        state: 'running', started_at_ms: 6 }];
      await tick(); await tick(); await settleAnnouncements();
      store.openTasks({ taskId: 'tarea-a' });
      await tick(); await tick();
      titleA?.focus();
      if (store.view.taskId !== 'tarea-a' || document.activeElement?.id !== 'task-title-tarea-a') {
        throw Error('A debe quedar abierta y enfocada mientras Z sigue cerrada');
      }
      const previousAnnouncementCount = liveRegion().querySelectorAll('p').length;
      store.taskDispatches['tarea-a'] = [{ id: 'turno-tarea-a', task_id: 'tarea-a', bot_id: 'bot-prueba', attempt: 1,
        state: 'done', started_at_ms: 6, ended_at_ms: 7, summary: 'Acta preparada.' }];
      store.taskDispatches['tarea-z'] = [{ id: 'turno-tarea-z', task_id: 'tarea-z', bot_id: 'bot-prueba', attempt: 1,
        state: 'done', started_at_ms: 6, ended_at_ms: 7, summary: 'Acta preparada.' }];
      await tick(); await tick(); await settleAnnouncements();
      if (document.activeElement?.id !== 'task-title-tarea-a') throw Error('entregar A debe restaurar el foco por id');
      if (store.view.taskId !== 'tarea-a') throw Error('entregar no debe cerrar la tarea abierta');
      const newAnnouncements = () => [...liveRegion().querySelectorAll('p')].slice(previousAnnouncementCount).map(node => node.textContent);
      const announcements = newAnnouncements();
      const announcementA = announcements.find(text => text.includes('Preparar el acta A'));
      const announcementZ = announcements.find(text => text.includes('Preparar el acta Z'));
      if (!announcementA?.includes('informe visto') || announcementA.includes('informe por revisar')
        || !announcementZ?.includes('informe por revisar') || announcementZ.includes('informe visto')) {
        throw Error('los avisos de ambas tareas deben sobrevivir al cambio de columna');
      }
      if (announcements.length !== 2) {
        throw Error('los cambios simultáneos deben conservar un aviso por tarea');
      }
      const announcementCount = announcements.length;
      await setDone('tarea-a');
      await settleAnnouncements();
      if (newAnnouncements().length !== announcementCount) throw Error('repetir el estado no debe repetir el anuncio');
      if (document.activeElement?.id !== 'task-title-tarea-a') throw Error('un evento repetido no debe perder el foco');
      parent.document.title = 'correcto';
    })().catch(error => parent.document.title = 'error ' + error.message);
    </script></body>`;
  await writeFile(path.join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>html,body{margin:0;width:100%;height:100%;overflow:hidden}iframe{border:0}</style>
    <iframe width="${width}" height="800" srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`);

  const run = spawnSync('chromium', [
    '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
    '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, '--window-size=1280,800',
    pathToFileURL(path.join(dir, 'index.html')).href,
  ], { encoding: 'utf8', timeout: 30_000 });
  if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
    t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    return;
  }
  assert.equal(run.status, 0, run.stderr);
  assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'correcto', `${width}px: ${run.stdout.match(/<title>(.*?)<\/title>/)?.[1]}`);
});
