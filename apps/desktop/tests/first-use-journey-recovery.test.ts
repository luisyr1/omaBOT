// Desde apps/desktop con jsdom disponible: node --test tests/first-use-journey-recovery.test.ts
// JSDOM comprueba el estado del DOM. Para validar recortes y desplazamiento a ambos anchos,
// repetir en Chromium el envío, abrir la tarjeta y revisar el informe tras finishOffline().
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import { build } from 'vite';

const require = createRequire(import.meta.url);
const request = 'Resume en tres puntos la reunión de ayer';
const title = 'Resumir la reunión de ayer';
const report = 'He dejado el resumen en tres puntos: acuerdos, responsables y próxima reunión el jueves.';

test('Primer encargo entregado durante una desconexión', async t => {
  try {
    require.resolve('jsdom');
  } catch (error) {
    if (process.env.JSDOM === '1') throw error;
    return t.skip('Se necesita jsdom para montar la galería en memoria');
  }
  const { JSDOM } = require('jsdom');
  const bundle = await build({
    logLevel: 'error',
    build: {
      write: false, target: 'esnext',
      lib: { entry: 'e2e/journey-gallery.ts', name: 'Journey', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  const script = output.find(item => item.type === 'chunk')!.code;

  for (const width of [480, 1280]) {
    await t.test(`Recuperar el informe en Tareas a ${width} px`, async t => {
      const dom = new JSDOM('<!doctype html><div id="app"></div>', {
        url: 'https://prueba.invalid/?start=chat', runScripts: 'outside-only', pretendToBeVisual: true,
      });
      const { window } = dom;
      t.after(() => window.close());
      window.innerWidth = width;
      window.matchMedia = (query: string) => Object.assign(new window.EventTarget(), {
        matches: width <= Number(query.match(/max-width: (\d+)px/)?.[1]),
      });
      window.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
      window.Element.prototype.getAnimations = () => [];
      window.Element.prototype.scrollIntoView = () => {};
      window.Element.prototype.scrollTo = () => {};
      window.structuredClone = structuredClone;
      window.eval(script);
      const journey = window.__journey;
      const document: Document = window.document;
      const find = (selector: string) => document.querySelector<HTMLElement>(selector);
      const text = (selector: string) => find(selector)?.textContent?.trim() ?? '';

      await t.waitFor(() => assert.ok(find('.welcome') && find('#msg[placeholder^="Escribe a Coordi"]')));
      const input = document.querySelector<HTMLTextAreaElement>('#msg')!;
      input.value = request;
      input.dispatchEvent(new window.Event('input', { bubbles: true }));
      const submit = document.querySelector<HTMLButtonElement>('form button[type="submit"]')!;
      await t.waitFor(() => assert.equal(submit.disabled, false));
      submit.click();
      await t.waitFor(() => assert.match(text('.dispatch-state'), /En curso/));
      assert.ok(find('.dispatch-badge')?.getAttribute('aria-label')?.includes('Coordi encarga la tarea a Redactor'));
      find('.dispatch-badge')!.click();

      const card = '.tasks article.current';
      const result = '.tasks aside .result';
      await t.waitFor(() => assert.equal(text(card + ' .state'), 'en curso'));
      assert.equal(text(card + ' .who'), 'Redactor');
      assert.equal(text('.tasks aside .atitle'), title);
      assert.ok(!text(result).includes(report));

      // Si el fin se filtra por un evento, el informe aparece antes de soltar la lectura.
      journey.holdDispatches(true);
      try {
        await journey.finishOffline();
        await t.waitFor(() => assert.ok(journey.dispatchesWaiting > 0));
        assert.equal(text('.tasks aside .atitle'), title);
        assert.match(text(result), /Leyendo el informe…/);
        assert.ok(!text(result).includes(report));
      } finally {
        journey.holdDispatches(false);
      }
      await t.waitFor(() => assert.match(text(result), /Redactor · Terminado/));
      assert.equal(text('.tasks aside .atitle'), title);
      assert.ok(text(result).includes(report), 'Falta el informe de Redactor en el encargo seguido');
      assert.equal(text(card + ' .state'), 'informe visto');
      const titles = [...document.querySelectorAll('.tasks article .title')];
      assert.deepEqual(titles.filter(el => el.textContent?.trim() === title).map(el => el.id),
        ['task-title-tarea-resumen']);
      assert.deepEqual(JSON.parse(JSON.stringify(journey.sent)), [
        { channel: 'canal-coordi', text: request, attachments: [] },
      ]);
    });
  }
});
