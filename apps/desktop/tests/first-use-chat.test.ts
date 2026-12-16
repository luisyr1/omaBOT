import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';
import { createServer } from './vite-server.ts';

const coord = { id: 'principal', name: 'Coordi', engine: 'fake', is_front: true, mascot_seed: 1, created_at_ms: 0 };
const writer = { ...coord, id: 'autor', name: 'Redactor', is_front: false, channel_id: 'directo' };
const channels = [
  { id: 'inicio', name: 'general', created_at_ms: 0 },
  { id: 'directo', name: 'dm-autor', bot_id: writer.id, created_at_ms: 0 },
  { id: 'grupo', name: 'edicion', members: [writer.id], created_at_ms: 0 },
];

test('antes de escribir, se distingue el directo de Redactor del canal donde también responde', async t => {
  const vite = await createServer({
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(() => vite.close());
  const [{ default: Chat }, { store }, { render }] = await Promise.all([
    vite.ssrLoadModule('/src/lib/Chat.svelte'),
    vite.ssrLoadModule('/src/lib/store.svelte.ts'),
    vite.ssrLoadModule('svelte/server'),
  ]);
  store.bots = [coord, writer];
  store.channels = channels;
  store.connection = { state: 'connected', socket: 'simulado' };
  const firstView = (name: string) => {
    store.current = name;
    return render(Chat).body.match(/<div class="welcome\b[^>]*>(.*?)<div class="chips\b/s)![1]
      .replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ');
  };
  assert.match(firstView('dm-autor'), /Redactor.*chat directo/);
  const group = firstView('edicion');
  assert.doesNotMatch(group, /chat directo/);
  assert.match(group, /#edicion.*Redactor/);
  assert.match(firstView('general'), /Coordi.*#general/);
});

test('el encargo anuncia juntos bot, tarea y estado al terminar', async t => {
  const require = createRequire(import.meta.url);
  try {
    require.resolve('jsdom');
  } catch (error) {
    if (process.env.JSDOM === '1') throw error;
    return t.skip('Se necesita jsdom para montar la galería en memoria');
  }
  const { JSDOM } = require('jsdom');
  const bundle = await build({
    logLevel: 'error',
    plugins: [{
      name: 'chat-dispatch-events',
      load: id => id === import.meta.filename ? `
        import '/e2e/journey-gallery.ts';
        export { emit } from '@tauri-apps/api/event';
      ` : null,
    }],
    build: {
      write: false, target: 'esnext',
      lib: { entry: import.meta.filename, name: 'Journey', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  const script = output.find(item => item.type === 'chunk')!.code;
  for (const width of [480, 1280]) {
    await t.test(`${width} px`, async t => {
      const { window } = new JSDOM('<!doctype html><div id="app"></div>', {
        url: 'https://prueba.invalid/?start=chat', runScripts: 'outside-only', pretendToBeVisual: true,
      });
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
      const { emit } = window.eval(script + '\nJourney');
      const document: Document = window.document;
      await t.waitFor(() => assert.ok(document.querySelector('#msg[placeholder^="Escribe a Coordi"]')));
      const input = document.querySelector<HTMLTextAreaElement>('#msg')!;
      input.value = 'Resume en tres puntos la reunión de ayer';
      input.dispatchEvent(new window.Event('input', { bubbles: true }));
      const submit = document.querySelector<HTMLButtonElement>('form button[type="submit"]')!;
      await t.waitFor(() => assert.equal(submit.disabled, false));
      submit.click();
      await t.waitFor(() => assert.ok(document.querySelector('.dispatch-msg')));

      // La galería ya tiene una segunda tarea asignada a Coordi.
      await emit('omabot:event', {
        type: 'dispatch_updated',
        dispatch: {
          id: 'intento-actas', task_id: 'tarea-actas', bot_id: 'bot-coordi', dispatched_by: 'bot-redactor',
          kind: 'work', attempt: 1, state: 'running', started_at_ms: Date.now(),
        },
      });
      await t.waitFor(() => assert.equal(document.querySelectorAll('.dispatch-msg').length, 2));

      const announcement = (bot: string, title: string, state: string) => {
        const messages = document.querySelectorAll('.dispatch-msg');
        assert.equal(messages.length, 2);
        const message = [...messages].find(item =>
          item.querySelector('.dispatch-badge')?.getAttribute('aria-label')?.includes(title));
        assert.ok(message, title);
        const regions = message.querySelectorAll('[aria-live], [role="status"], [role="alert"]');
        assert.equal(regions.length, 1);
        const region = regions[0];
        assert.equal(region.closest('[aria-hidden="true"], [hidden], [inert]'), null);
        assert.equal(region.getAttribute('aria-live'), 'polite');
        assert.equal(region.getAttribute('aria-atomic'), 'true');
        const describedBy = message.querySelector('.dispatch-badge')?.getAttribute('aria-describedby');
        assert.ok(describedBy && /^\S+$/.test(describedBy));
        assert.equal([...document.querySelectorAll('[id]')].filter(node => node.id === describedBy).length, 1);
        assert.equal(document.getElementById(describedBy), region);
        const text = region.textContent.replace(/\s+/g, ' ').trim();
        assert.deepEqual(text.split(' · ').slice(0, 3), [bot, title, state]);
        return region;
      };
      const summary = (state: string) => announcement('Redactor', 'Resumir la reunión de ayer', state);
      const minutes = () => announcement('Coordi', 'Ordenar las actas', 'En curso');
      const first = summary('En curso');
      const second = minutes();
      const ids = [first.id, second.id];
      await window.__journey.finish();
      assert.equal(summary('Terminado'), first);
      assert.equal(minutes(), second);
      assert.deepEqual([first.id, second.id], ids);
    });
  }
});

// Se ejecuta dentro del marco. El chat, los borradores y el envío son reales hasta la API.
async function checkChat({ Chat, mount, tick, store, api }, bots, channels) {
  const sent = [];
  store.bots = bots;
  store.channels = channels;
  store.connection = { state: 'connected', socket: 'simulado' };
  store.loadHistory = store.loadLastUsage = async () => {};
  api.compactionThreshold = async () => null;
  api.sendMessage = async (id, text) => {
    sent.push([id, text]);
    return { delivery: 'queued' };
  };
  mount(Chat, { target: document.body });
  const input = document.querySelector('#msg');
  const open = async (bot, draft, destination, channel?: string) => {
    if (channel) await store.open(channel);
    else await store.openBot(bot);
    await tick();
    const [greeting, route] = document.querySelectorAll('.welcome p');
    const thread = document.querySelector('.thread').getBoundingClientRect();
    for (const [label, expected] of [[greeting, bot.name], [route, destination]]) {
      const rect = label.getBoundingClientRect();
      if (!label.innerText.includes(expected) || !rect.width || label.scrollWidth > label.clientWidth
        || rect.left < 0 || rect.right > innerWidth || rect.top < thread.top || rect.bottom > thread.bottom) {
        throw Error('Destino oculto o incorrecto: ' + expected);
      }
    }
    if (input.value !== draft) throw Error('Borrador incorrecto en ' + bot.name);
  };
  const write = async text => {
    input.value = text;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await tick();
  };
  const [coord, writer] = bots;
  await open(coord, '', '#general');
  await write('Organiza la reunión');
  await open(writer, '', 'chat directo');
  await write('Resume el acta');
  await open(writer, '', '#edicion', 'edicion');
  await open(coord, 'Organiza la reunión', '#general');
  await open(writer, 'Resume el acta', 'chat directo');
  if (sent.length) throw Error('Cambiar de conversación envió un mensaje');
  input.form.requestSubmit();
  await tick();
  await open(coord, 'Organiza la reunión', '#general');
  input.form.requestSubmit();
  await tick();
  await open(writer, '', 'chat directo');
  return sent;
}

test('cambiar de conversación conserva cada borrador y envía al destino visible', async t => {
  const bundle = await build({
    logLevel: 'error',
    plugins: [{
      name: 'first-use-chat',
      load: id => id === import.meta.filename ? `
        import '/src/app.css';
        export { default as Chat } from '/src/lib/Chat.svelte';
        export { mount, tick } from 'svelte';
        export { api } from '/src/lib/api.ts';
        export { store } from '/src/lib/store.svelte.ts';
      ` : null,
    }],
    build: {
      write: false, target: 'esnext',
      lib: { entry: import.meta.filename, name: 'ChatTest', formats: ['iife'] },
      rollupOptions: { output: { inlineDynamicImports: true } },
    },
  });
  const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
  const dir = await mkdtemp(join(tmpdir(), 'first-chat-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, 'chat.css'), output.find(item => item.fileName.endsWith('.css'))!.source);
  await writeFile(join(dir, 'chat.js'), output.find(item => item.type === 'chunk')!.code + `
    (${checkChat})(ChatTest, ${JSON.stringify([coord, writer])}, ${JSON.stringify(channels)})
      .then(sent => parent.document.title = JSON.stringify([innerWidth, sent]),
        error => parent.document.title = String(error));`);
  const page = join(dir, 'index.html');
  for (const width of [480, 1280]) {
    await t.test(`${width} px`, async t => {
      await writeFile(page, `<!doctype html><meta charset="utf-8">
        <iframe width="${width}" height="800" srcdoc='<!doctype html><link rel="stylesheet" href="chat.css">
          <body style="display:grid"><script src="chat.js"></script>'></iframe>`);
      const run = spawnSync('chromium', [
        '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
        '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
      ], { encoding: 'utf8', timeout: 30000 });
      if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
        return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
      }
      assert.equal(run.status, 0, run.stderr);
      assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1],
        JSON.stringify([width, [['directo', 'Resume el acta'], ['inicio', 'Organiza la reunión']]]));
    });
  }
});
