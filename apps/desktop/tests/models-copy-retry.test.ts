import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';
import { build } from 'vite';

const require = createRequire(import.meta.url);
const enabled = process.env.JSDOM === '1' || (() => {
  try { return !!require.resolve('jsdom'); } catch { return false; }
})();

const bundle = enabled && await build({
  logLevel: 'error',
  plugins: [{
    name: 'models-copy-retry', enforce: 'pre',
    load(id) {
      if (id.endsWith('/tests/models-copy-retry.test.ts')) return `
        import { mount, tick, unmount } from 'svelte';
        import ModelsView from '../src/lib/ModelsView.svelte';
        import { api } from '../src/lib/api';
        import { store } from '../src/lib/store.svelte';
        export async function check() {
          const entry = {
            id: 'fake-cli', display_name: 'Motor ficticio', kind: 'cli', base_url: null,
            status: { state: 'ready' }, models: [], install: { action: 'install', method: 'official', command: 'orden ficticia' },
          };
          Object.assign(store, {
            connected: true, enginesLoading: false,
            engines: { engines: [entry], checked_at_ms: Date.now(), default_engine: entry.id },
          });
          let testEngineCalls = 0;
          api.testEngine = async () => { testEngineCalls++; throw Error('fallo ajeno'); };
          api.setEngineConfig = async () => { throw Error('no debe llamarse'); };
          const app = mount(ModelsView, { target: document.body });
          await tick();
          const button = [...document.querySelectorAll('button')].find(item => item.textContent.trim() === 'Copiar');
          if (!button) throw Error('Falta el botón Copiar');
          const text = () => document.body.textContent || '';
          const copyError = () => document.querySelector('.install [role="alert"]')?.textContent || '';
          const assertState = (condition, message) => { if (!condition) throw Error(message + ' · ' + text()); };

          // Conserva un error ajeno al copiar y al fallar la copia.
          [...document.querySelectorAll('button')].find(item => item.textContent.includes('Probar')).click();
          await tick();
          await Promise.resolve();
          await tick();
          assertState(text().includes('fallo ajeno'), 'No se mostró el error ajeno de configuración');

          const pending = [];
          const writes = [];
          Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {
            writeText(value) {
              writes.push(value);
              const resolver = Promise.withResolvers();
              pending.push(resolver);
              return resolver.promise;
            },
          } });
          const realSetTimeout = window.setTimeout.bind(window);
          const timers = [];
          window.setTimeout = (callback, delay, ...args) => {
            if (delay === 2000) { timers.push(() => callback(...args)); return timers.length; }
            return realSetTimeout(callback, delay, ...args);
          };
          const flush = async () => { await Promise.resolve(); await Promise.resolve(); await tick(); };

          // Éxito y reintento rechazado: el reintento limpia el éxito de inmediato;
          // el temporizador y la respuesta antigua no pueden alterar el nuevo intento.
          button.click();
          await flush();
          assertState(writes.length === 1 && writes[0] === 'orden ficticia', 'El primer clic no hizo una única escritura simulada');
          assertState(!text().includes('Copiado') && !copyError(), 'Se mostró un resultado antes de resolver la copia');
          pending[0].resolve();
          await flush();
          assertState(text().includes('Copiado'), 'El intento vigente no mostró éxito');
          button.click();
          await tick();
          assertState(writes.length === 2 && !text().includes('Copiado') && !copyError(), 'El reintento no limpió el éxito anterior');
          timers[0]();
          await tick();
          assertState(!text().includes('Copiado') && !copyError(), 'Un temporizador antiguo alteró el reintento pendiente');
          pending[1].reject(Error('rechazo actual'));
          await flush();
          assertState(copyError().includes('rechazo actual') && !text().includes('Copiado'), 'El rechazo vigente dejó mensajes contradictorios');
          assertState(text().includes('fallo ajeno'), 'La copia borró un error ajeno');

          // Rechazo seguido de éxito: el reintento limpia solo el error de copia.
          button.click();
          await tick();
          assertState(writes.length === 3 && !copyError(), 'El nuevo intento no limpió el error de copia');
          pending[2].reject(Error('rechazo anterior'));
          await flush();
          assertState(copyError().includes('rechazo anterior'), 'No se mostró el rechazo vigente');
          button.click();
          await tick();
          assertState(writes.length === 4 && !copyError(), 'El éxito no limpió el error de copia anterior');
          pending[3].resolve();
          await flush();
          assertState(text().includes('Copiado') && !copyError(), 'No se mostró el éxito tras el rechazo');
          assertState(text().includes('fallo ajeno'), 'El éxito de copia borró un error ajeno');

          // Un éxito antiguo no puede reemplazar el rechazo del reintento vigente.
          button.click();
          await tick();
          button.click();
          await tick();
          assertState(writes.length === 6, 'Cada clic debe hacer exactamente una escritura');
          pending[5].reject(Error('rechazo vigente'));
          await flush();
          pending[4].resolve();
          await flush();
          assertState(copyError().includes('rechazo vigente') && !text().includes('Copiado'), 'Un éxito tardío pisó el rechazo vigente');

          // Respuesta y temporizador antiguos tampoco pueden cambiar un intento nuevo.
          button.click();
          await tick();
          button.click();
          await tick();
          assertState(writes.length === 8, 'Cada clic debe hacer exactamente una escritura');
          pending[7].resolve();
          await flush();
          pending[6].reject(Error('rechazo tardío'));
          await flush();
          assertState(text().includes('Copiado') && !copyError(), 'Un rechazo tardío pisó el éxito vigente');
          timers[1]();
          await tick();
          assertState(text().includes('Copiado'), 'Un temporizador antiguo borró el éxito vigente');
          assertState(writes.length === 8 && writes.every(value => value === 'orden ficticia'), 'Se hicieron escrituras inesperadas');
          assertState(testEngineCalls === 1, 'Copiar volvió a llamar a la API de prueba');
          await unmount(app);
        }
      `;
      if (id.endsWith('/store.svelte.ts')) return `export const store = { engines: null, enginesLoading: false, connected: true, async loadEngines() {} };`;
      if (id.endsWith('/api.ts')) return `export const api = {};`;
      if (id.endsWith('/engineinstall.ts')) return `export const INSTALL_DISCLAIMER = 'omaBOT no lo ejecuta'; export const installLead = () => 'Para instalarla:';`;
      if (id.endsWith('/status.ts')) return `export const engineStatus = () => ({ cls: '', text: 'Lista' });`;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/models-copy-retry.test.ts', formats: ['iife'], name: 'ModelsCopies' },
  },
});

test('Modelos conserva solo el resultado de copia vigente y no ejecuta la orden', {
  skip: !enabled && 'Falta jsdom en la ruta de módulos',
}, async t => {
  assert.ok(bundle);
  const { JSDOM } = require('jsdom');
  const dom = new JSDOM('<!doctype html><body></body>', { runScripts: 'outside-only' });
  t.after(() => dom.window.close());
  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  await dom.window.eval(output.find(item => item.type === 'chunk')!.code + '\nModelsCopies.check()');
});
