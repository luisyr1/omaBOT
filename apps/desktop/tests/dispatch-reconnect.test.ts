// Galería real en memoria. NODE_PATH puede apuntar a una instalación externa de JSDOM.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { build } from 'vite';

const require = createRequire(import.meta.url);
let available = false;
try { available = !!require.resolve('jsdom'); } catch { /* opcional */ }

async function until(check: () => boolean) {
  for (let i = 0; i < 200; i++) {
    if (check()) return;
    await delay(10);
  }
  assert.fail(String(check));
}

test('Tarjeta del encargo tras un corte', { skip: !available && 'Requiere JSDOM externo' }, async (t) => {
  const { JSDOM } = require('jsdom');
  const result = await build({
    logLevel: 'error',
    plugins: [{
      name: 'datos-de-la-galeria',
      enforce: 'pre',
      transform(code, id) {
        if (id.endsWith('/journey-gallery.ts')) return code.replace(
          "await putTask(task, 'task_created');", "$& if (window.cutAfterTask) await cut();",
        ).replace('const channelFor =', `
          if (window.twoChats) {
            bots.push({ ...redactor, id: 'bot-nube', name: 'Nube', channel_id: 'canal-nube' });
            channels.push({ ...direct, id: 'canal-nube', name: 'nube', bot_id: 'bot-nube', members: ['bot-nube'] });
          }
          const channelFor =`) + `
          Object.assign(window, { store, attempts: () => dispatches, tasks: () => tasks });
        `;
      },
    }],
    build: { write: false, minify: false, rollupOptions: {
      input: 'e2e/journey-gallery.ts', output: { format: 'iife', inlineDynamicImports: true },
    } },
  });
  const bundle = result.output.find((item) => item.type === 'chunk').code;
  const scenarios = [
    { during: false, replay: false }, { during: false, replay: true },
    { during: true, replay: false }, { during: true, replay: true },
    { during: true, replay: false, scenario: 'cambio de canal' },
    { during: true, replay: false, scenario: 'reintento' },
    { during: true, replay: false, scenario: 'informe retenido' },
    { during: true, replay: false, scenario: 'corte tras crear la tarea' },
    { during: true, replay: true, scenario: 'corte tras crear la tarea' },
    { during: true, replay: false, exclude: 'coincidencia ambigua' },
    ...['general', 'nube'].flatMap(active => [
      ...[false, true].map(replay => ({
        during: true, replay, scenario: `dos conversaciones con ${active} activo`, active,
      })),
      { during: true, replay: false, scenario: `dos cortes con ${active} activo`, active, secondCut: true },
    ]),
  ];
  for (const width of [480, 1280]) for (const { during, replay, exclude, scenario, active, secondCut } of scenarios) {
    const name = `${exclude ?? scenario ?? (during ? 'delegación durante' : 'delegación antes')}, reproducción ${replay}`;
    await t.test(`${width} px, ${name}`, async (t) => {
      const { window: w } = new JSDOM('<div id="app"></div>', {
        url: 'http://galeria.invalid/?start=chat', runScripts: 'outside-only', pretendToBeVisual: true,
      });
      t.after(() => w.close());
      Object.assign(w, {
        innerWidth: width, structuredClone, TextEncoder, TextDecoder,
        matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
        ResizeObserver: class { observe() {} unobserve() {} disconnect() {} },
      });
      w.HTMLElement.prototype.scrollIntoView = () => {};
      w.HTMLElement.prototype.scrollTo = () => {};
      w.Element.prototype.getAnimations = () => [];
      w.twoChats = !!active;
      w.eval(bundle);
      const { store, __journey: gallery, document } = w;
      const cards = () => document.querySelectorAll('.dispatch-badge');
      await until(() => store.channel && store.taskLoadState === 'ready');
      w.cutAfterTask = scenario === 'corte tras crear la tarea';
      const request = 'Resume en tres puntos la reunión de ayer';
      if (active) {
        await store.open('nube');
        await store.send(request);
        await store.open('general');
      }
      await store.send(request);
      if (active === 'nube') await store.open('nube');
      if (during && !w.cutAfterTask) await gallery.cut();
      await until(() => w.attempts().length === 1);
      const [dispatch] = w.attempts();
      if (w.cutAfterTask) assert.ok(store.taskById(dispatch.task_id));
      assert.equal(cards().length, during ? 0 : 1);
      if (!during) await gallery.cut();
      const [task] = w.tasks();
      if (active) {
        const second = { ...dispatch, id: 'intento-nube', task_id: 'tarea-nube', dispatched_by: 'bot-nube' };
        w.tasks().push({ ...task, id: second.task_id, created_by_bot_id: second.dispatched_by });
        w.attempts().push(second);
        const repeat = () => {
          for (const attempt of [dispatch, second]) store.apply({ type: 'dispatch_updated', dispatch: attempt });
        };
        await gallery.reconnect();
        if (replay) repeat();
        await until(() => store.taskLoadState === 'ready' &&
          [dispatch, second].every(d => store.taskDispatches[d.task_id]?.length));
        if (secondCut) {
          await gallery.cut();
          await gallery.reconnect();
          await until(() => store.taskLoadState === 'ready');
        }
        async function verifyBoth() {
          for (const channel of [active, active === 'general' ? 'nube' : 'general', active]) {
            await store.open(channel);
            const expected = channel === 'general' ? dispatch : second;
            await delay(0);
            assert.equal(cards().length, 1, channel);
            assert.equal(cards()[0].getAttribute('aria-describedby'), `dispatch-state-${expected.id}`);
          }
          assert.deepEqual(Array.from(store.chatDispatches, d => d.id).sort(), [second.id, dispatch.id]);
          assert.deepEqual(Array.from(gallery.sent, m => m.channel), ['canal-nube', 'canal-coordi']);
        }
        await verifyBoth();
        repeat();
        repeat();
        await store.reload();
        await verifyBoth();
        return;
      }
      // Mismo origen y destino, pero peticiones distintas, antiguas o de otro interlocutor.
      for (const extra of [
        { id: 'otra', description: exclude === 'coincidencia ambigua' ? task.description : 'Otro pedido' },
        { id: 'antigua', created_at_ms: task.created_at_ms - 60_000 },
        { id: 'ajena', created_by_bot_id: 'otro-bot' },
      ]) {
        w.tasks().push({ ...task, ...extra });
        w.attempts().push({ ...dispatch, id: extra.id, task_id: extra.id, dispatched_by: extra.created_by_bot_id ?? dispatch.dispatched_by });
      }
      w.attempts().push({ ...dispatch, id: 'revision', kind: 'review' });
      const event = { type: 'dispatch_updated', dispatch };
      if (scenario === 'informe retenido') {
        w.attempts()[0] = { ...dispatch, state: 'done', summary: 'Informe recuperado' };
        gallery.holdDispatches(true);
      }
      if (scenario === 'cambio de canal' || scenario === 'reintento') gallery.holdDispatches(true);
      if (scenario === 'reintento') gallery.failDispatches(true);
      await gallery.reconnect();
      if (scenario === 'reintento') {
        await until(() => gallery.dispatchesWaiting > 0);
        gallery.holdDispatches(false);
        await until(() => gallery.dispatchesWaiting === 0);
        assert.equal(store.taskDispatches[dispatch.task_id], undefined);
        gallery.failDispatches(false);
        await store.loadTasks();
      }
      if (scenario === 'informe retenido') {
        await until(() => gallery.dispatchesWaiting > 0);
        store.apply(event);
        store.apply(event);
        gallery.holdDispatches(false);
      }
      if (scenario === 'cambio de canal') {
        await until(() => gallery.dispatchesWaiting > 0);
        await store.open('redactor');
        gallery.holdDispatches(false);
      }
      if (replay) store.apply(event);
      await until(() => store.taskDispatches[dispatch.task_id]?.length === 2 &&
        ['otra', 'antigua', 'ajena'].every(id => store.taskDispatches[id]?.length));
      await delay(0);
      if (exclude || scenario === 'cambio de canal') {
        assert.equal(gallery.sent.length, 1);
        assert.equal(store.chatDispatches.length, 0);
        assert.equal(cards().length, 0);
        if (exclude) return;
        await store.open('general');
        await until(() => cards().length === 1);
      }
      function verify() {
        assert.equal(gallery.sent.length, 1);
        assert.equal(cards().length, 1);
        assert.equal(cards()[0].getAttribute('aria-describedby'), 'dispatch-state-intento-resumen');
        assert.match(cards()[0].getAttribute('aria-label'), /Coordi encarga la tarea a Redactor: Resumir la reunión de ayer/);
        assert.deepEqual(structuredClone(store.chatDispatches.map(d => [d.id, d.task_id, d.bot_id, d.dispatched_by])),
          [['intento-resumen', 'tarea-resumen', 'bot-redactor', 'bot-coordi']]);
      }
      verify();
      store.apply(event);
      store.apply(event);
      await delay(0);
      verify();
      if (scenario === 'informe retenido') {
        assert.match(cards()[0].textContent, /Terminado/);
        assert.equal(store.workDispatchOf(dispatch.task_id).summary, 'Informe recuperado');
        assert.equal(store.taskDispatches[dispatch.task_id][0].summary, 'Informe recuperado');
        return;
      }
      // El informe en vivo adelanta a una lectura que todavía devuelve «En curso».
      gallery.holdDispatches(true);
      const pending = store.loadTaskDispatches(dispatch.task_id);
      await until(() => gallery.dispatchesWaiting > 0);
      store.apply({ type: 'dispatch_updated', dispatch: { ...dispatch, state: 'done', summary: 'Informe nuevo' } });
      gallery.holdDispatches(false);
      assert.equal(await pending, true);
      store.apply(event);
      await delay(0);
      verify();
      assert.equal(store.taskDispatches[dispatch.task_id][0].summary, 'Informe nuevo');
      assert.match(cards()[0].textContent, /Terminado/);
      await store.open('redactor');
      await delay(0);
      // El directo del propio destinatario también muestra la tarjeta según chatDispatches.
      verify();
    });
  }
});
