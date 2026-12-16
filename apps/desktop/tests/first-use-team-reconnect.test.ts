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
    name: 'team-reconnect', enforce: 'pre',
    load(id) {
      if (id.endsWith('/tests/first-use-team-reconnect.test.ts')) return `
        import '../e2e/team-gallery';
        export { api } from '../src/lib/api';
        export { store } from '../src/lib/store.svelte';
      `;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/first-use-team-reconnect.test.ts', formats: ['iife'], name: 'Team' },
  },
});

for (const width of [480, 1280]) {
  for (const scenario of ['bots', 'team', 'alta', 'alta con estado']) {
    test(`Reconexión del equipo en ${scenario} a ${width} px`, {
      skip: !enabled && 'Falta jsdom',
    }, async t => {
      assert.ok(bundle);
      const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
      const { JSDOM } = require('jsdom');
      const creating = scenario.startsWith('alta');
      const screen = creating ? 'team' : scenario;
      const state = creating ? 'solo' : 'equipo';
      const { window } = new JSDOM('<div id="app"></div>', {
        url: `https://app.invalid/?screen=${screen}&state=${state}`, runScripts: 'outside-only', pretendToBeVisual: true,
      });
      t.after(() => window.close());
      Object.assign(window, {
        innerWidth: width, structuredClone,
        matchMedia: (query: string) => ({
          matches: width <= Number(query.match(/max-width: (\d+)px/)?.[1]),
          addEventListener() {}, removeEventListener() {},
        }),
      });
      window.Element.prototype.getAnimations = () => [];
      window.Element.prototype.scrollIntoView = () => {};
      window.Element.prototype.scrollTo = () => {};
      const { api, store } = window.eval(output.find(item => item.type === 'chunk')!.code + '\nTeam');
      const gallery = window.__gallery;
      const doc: Document = window.document;
      const guide = screen === 'team';
      const rows = guide ? '.card' : 'section[aria-label="Bots y permisos"] button.row';
      const label = (name: string) => [...doc.querySelectorAll(rows)]
        .find(row => row.querySelector('strong')?.textContent?.trim() === name)
        ?.querySelector('.availability :is(strong, b)')?.textContent?.trim();
      const permissions = () => doc.querySelector('[data-bot="bot-redactor"]')?.textContent ?? '';
      async function until(check: () => boolean) {
        for (let i = 0; i < 100; i++) {
          if (check()) return;
          await new Promise(resolve => setTimeout(resolve, 10));
        }
        assert.fail(String(check));
      }
      function unknown() {
        for (const name of ['Redactor', 'Investigador']) assert.equal(label(name), 'Estado sin confirmar', name);
      }
      if (creating) {
        const add = () => doc.querySelector('[data-proposal="writer"]')?.closest('.card')
          ?.querySelector<HTMLButtonElement>('button.primary:enabled');
        await until(() => store.teamLoad === 'ready' && !!add());
        const initial = Promise.withResolvers<unknown>();
        let requests = 0;
        api.botStates = () => {
          requests++;
          return initial.promise;
        };
        add()!.click();
        await until(() => !!label('Redactor'));
        assert.equal(label('Redactor'), 'Estado sin confirmar', 'Alta sin estado');
        assert.equal(requests, 1);
        const idle = [{ bot_id: 'bot-writer', state: 'idle' }];
        if (scenario === 'alta con estado') {
          initial.resolve(idle);
          await until(() => label('Redactor') === 'Disponible');
          assert.deepEqual([...gallery.created], ['bot-writer']);
          return;
        }
        await gallery.disconnect();
        const partial = [{ bot_id: 'bot-coordi', state: 'idle' }];
        api.botStates = async () => partial;
        await gallery.reconnect();
        await until(() => store.teamLoad === 'ready');
        assert.equal(label('Redactor'), 'Estado sin confirmar', 'Respuesta sin Redactor');

        await gallery.disconnect();
        api.botStates = async () => [...partial, { bot_id: 'bot-writer', state: 'working' }];
        await gallery.reconnect();
        await until(() => label('Redactor') === 'Trabajando');
        initial.resolve(idle);
        await new Promise(resolve => setTimeout(resolve, 0));
        assert.equal(label('Redactor'), 'Trabajando');
        assert.deepEqual([...gallery.created], ['bot-writer']);
        assert.equal(doc.querySelectorAll('[data-bot="bot-writer"]').length, 1);
        return;
      }
      await until(() => label('Redactor') === 'Disponible' && (!guide || permissions().includes('Usa los permisos')));
      const readMode = api.permissionMode;
      const globalMode = Promise.withResolvers<unknown>();
      const oldMode = Promise.withResolvers<unknown>();
      const oldStates = Promise.withResolvers<unknown>();
      api.botStates = () => oldStates.promise;
      api.permissionMode = (id?: string) => {
        if (!id) return globalMode.promise;
        return id === 'bot-redactor' ? oldMode.promise : readMode(id);
      };
      await gallery.disconnect();
      unknown();
      if (guide) assert.match(permissions(), /Permisos sin confirmar/);
      await gallery.reconnect();
      if (guide) {
        assert.match(permissions(), /Permisos sin confirmar/);
        globalMode.resolve({ global: 'auto', effective: 'auto' });
        await until(() => permissions().includes('Comprobando'));
      }
      unknown();
      await gallery.disconnect();
      if (guide) {
        for (const line of doc.querySelectorAll('.card .permissions')) {
          assert.match(line.textContent ?? '', /Permisos sin confirmar/);
        }
      }
      const current = Promise.withResolvers<unknown>();
      api.botStates = () => current.promise;
      api.permissionMode = (id?: string) => id === 'bot-redactor' ? Promise.reject(Error('Fallo simulado')) : readMode(id);
      await gallery.reconnect();
      if (guide) await until(() => permissions().includes('no se pudieron leer'));
      unknown();
      current.resolve([
        { bot_id: 'bot-redactor', state: 'working' },
        { bot_id: 'bot-investigador', state: 'waiting_approval' },
      ]);
      await until(() => label('Redactor') === 'Trabajando' && label('Investigador') === 'Espera tu decisión');
      oldStates.resolve([{ bot_id: 'bot-redactor', state: 'idle' }]);
      oldMode.resolve({ effective: 'auto', global: 'auto' });
      await new Promise(resolve => setTimeout(resolve, 0));
      assert.equal(label('Redactor'), 'Trabajando');
      assert.equal(label('Investigador'), 'Espera tu decisión');
      if (guide) {
        assert.match(permissions(), /no se pudieron leer/);
        api.permissionMode = readMode;
        const retry = [...doc.querySelectorAll('button')].find(el => el.textContent?.trim() === 'Volver a comprobar');
        assert.ok(retry);
        retry.click();
        await until(() => permissions().includes('Usa los permisos'));
      }
      await gallery.disconnect();
      api.botStates = async () => { throw Error('Fallo simulado'); };
      await gallery.reconnect();
      await until(() => store.teamLoad === 'error');
      unknown();
      await gallery.disconnect();
      api.botStates = async () => [{ bot_id: 'bot-redactor', state: 'idle' }];
      await gallery.reconnect();
      await until(() => label('Redactor') === 'Disponible');
      assert.equal(label('Investigador'), 'Estado sin confirmar');
    });
  }
}
