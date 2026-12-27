// Copia de la orden sugerida en Modelos (#502), sin ejecutar instalaciones.
// Ejecutar desde apps/desktop con:
// NODE_PATH=/tmp/omabot-750-dom/node_modules JSDOM=1 node --test tests/models-install-copy.test.ts
// JSDOM comprueba DOM y portapapeles simulado; no cubre geometría ni navegador real.
// Los reintentos se cubren en otra tarea: hoy éxito→rechazo puede dejar «Copiado»
// junto al error; rechazo→éxito puede conservar el error; y un temporizador antiguo
// puede borrar el indicador de éxito de un intento posterior.

import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';
import { build } from 'vite';

const require = createRequire(import.meta.url);
let JSDOM: any;
try {
  ({ JSDOM } = require('jsdom'));
} catch (error) {
  if (process.env.JSDOM === '1') throw error;
}
const enabled = process.env.JSDOM === '1' || !!JSDOM;

const bundle = enabled && await build({
  logLevel: 'error',
  plugins: [{
    name: 'models-install-copy-test',
    load(id) {
      if (id.endsWith('/tests/models-install-copy.test.ts')) return `
        export { mount, tick } from 'svelte';
        export { default as ModelsView } from '../src/lib/ModelsView.svelte';
        export { api } from '../src/lib/api.ts';
        export { store } from '../src/lib/store.svelte.ts';
      `;
    },
  }],
  build: {
    write: false,
    target: 'esnext',
    lib: { entry: 'tests/models-install-copy.test.ts', name: 'ModelsTest', formats: ['iife'] },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});

const command = 'comando-ficticio --primero valor --último cierre';

async function mountModels(t: any) {
  assert.ok(bundle);
  assert.ok(JSDOM);
  const dom = new JSDOM('<!doctype html><body><main></main></body>', {
    url: 'https://prueba.invalid/',
    runScripts: 'outside-only',
    pretendToBeVisual: true,
  });
  t.after(() => dom.window.close());

  const { window } = dom;
  const writes: Array<{ value: string; resolve: () => void; reject: (error: Error) => void }> = [];
  Object.defineProperty(window.navigator, 'clipboard', {
    configurable: true,
    value: {
      writeText(value: string) {
        return new Promise<void>((resolve, reject) => writes.push({ value, resolve, reject }));
      },
    },
  });

  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  const script = output.find(item => item.type === 'chunk')!.code;
  const app = window.eval(script + '\nModelsTest');
  const { api, mount, ModelsView, store, tick } = app;
  const apiCalls: string[] = [];
  for (const key of Object.keys(api)) {
    if (typeof api[key] === 'function') {
      api[key] = (...args: unknown[]) => {
        apiCalls.push(`${key}:${args.join(',')}`);
        return Promise.resolve(undefined);
      };
    }
  }
  store.engines = {
    checked_at_ms: Date.now(),
    default_engine: 'motor-ficticio',
    engines: [{
      id: 'motor-ficticio',
      display_name: 'Motor ficticio',
      kind: 'cli',
      available: false,
      status: { state: 'not_installed' },
      models: [],
      has_api_key: false,
      needs_api_key: false,
      install: { action: 'install', method: 'omarchy', command },
    }],
  };
  store.connection = { state: 'connected', socket: 'simulado' };
  mount(ModelsView, { target: window.document.querySelector('main')! });
  await tick();

  return {
    window,
    tick,
    button: window.document.querySelector<HTMLButtonElement>('.install button')!,
    install: window.document.querySelector('.install')!,
    card: window.document.querySelector('article.engine')!,
    writes,
    apiCalls,
    store,
  };
}

test('Modelos muestra y copia la orden Omarchy, con estados de portapapeles controlados', {
  skip: !enabled && 'Falta jsdom; usa JSDOM=1 y NODE_PATH para ejecutar la prueba de integración',
}, async t => {
  await t.test('no anuncia éxito mientras la primera copia sigue pendiente y confirma el éxito al resolver', async t => {
    const view = await mountModels(t);
    assert.equal(view.button.textContent?.trim(), 'Copiar');
    assert.equal(view.install.querySelector('code')?.textContent, command);
    assert.match(view.install.textContent ?? '', /omaBOT no lo ejecuta/);
    assert.match(view.install.textContent ?? '', /cópialo y pégalo en una terminal/);
    assert.deepEqual(view.writes, []);
    assert.deepEqual(view.apiCalls, []);

    view.button.click();
    await view.tick();
    assert.deepEqual(view.writes.map(write => write.value), [command]);
    assert.equal(view.button.textContent?.trim(), 'Copiar', 'no debe adelantarse al await del portapapeles');
    assert.deepEqual(view.apiCalls, []);

    view.writes[0].resolve();
    await t.waitFor(() => assert.equal(view.button.textContent?.trim(), 'Copiado'));
    assert.equal(view.card.querySelector('[role="alert"]'), null);
    assert.deepEqual(view.writes.map(write => write.value), [command]);
    assert.deepEqual(view.apiCalls, []);
  });

  await t.test('un rechazo inicial muestra error y nunca anuncia Copiado', async t => {
    const view = await mountModels(t);
    view.button.click();
    await view.tick();
    assert.deepEqual(view.writes.map(write => write.value), [command]);
    assert.equal(view.button.textContent?.trim(), 'Copiar');
    assert.deepEqual(view.apiCalls, []);

    view.writes[0].reject(new Error('rechazo ficticio'));
    await t.waitFor(() => assert.match(view.card.querySelector('[role="alert"]')?.textContent ?? '', /No se pudo copiar/));
    assert.equal(view.button.textContent?.trim(), 'Copiar', 'un rechazo no debe anunciar éxito');
    assert.deepEqual(view.writes.map(write => write.value), [command]);
    assert.deepEqual(view.apiCalls, []);
  });

});

test('el paso manual exige confirmación y descarta selecciones antiguas', {
  skip: !enabled && 'Falta jsdom; usa JSDOM=1 y NODE_PATH para ejecutar la prueba de integración',
}, async t => {
  const view = await mountModels(t);
  const detections: boolean[] = [];
  view.store.loadEngines = async (refresh: boolean) => { detections.push(refresh); };
  const click = async (label: string) => {
    const button = [...view.card.querySelectorAll('button')].find(button => button.textContent?.trim() === label);
    assert.ok(button, `Falta ${label}`);
    button.click();
    await view.tick();
  };
  const confirmation = () => view.card.querySelector('[aria-label="Confirmar paso manual"]');

  await click('Ya he terminado');
  assert.match(confirmation()?.textContent ?? '', /Omarchy/);
  assert.match(confirmation()?.textContent ?? '', /comando-ficticio --primero valor --último cierre/);
  assert.deepEqual(detections, []);
  await click('Cancelar');
  assert.equal(confirmation(), null);
  assert.deepEqual(detections, []);

  await click('Ya he terminado');
  view.store.engines.engines[0].install.command = 'otra orden ficticia';
  await view.tick();
  assert.equal(confirmation(), null);
  assert.deepEqual(detections, []);

  await click('Ya he terminado');
  assert.match(confirmation()?.textContent ?? '', /otra orden ficticia/);
  await click('Confirmar y volver a detectar');
  assert.equal(confirmation(), null);
  assert.deepEqual(detections, [true]);
  assert.deepEqual(view.writes, []);
  assert.deepEqual(view.apiCalls, []);
});
