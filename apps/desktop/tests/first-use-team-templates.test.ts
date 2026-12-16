import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

const entry = `
  import { mount } from 'svelte';
  import TeamSetup from '../src/lib/TeamSetup.svelte';
  import { api } from '../src/lib/api';
  import { store } from '../src/lib/store.svelte';
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  export async function check() {
    const failures = [];
    const expect = (ok, message) => { if (!ok) failures.push(message); };
    // JSDOM no implementa el desplazamiento; Chromium usa el suyo.
    if (!Element.prototype.scrollIntoView) Element.prototype.scrollIntoView = () => {};
    addEventListener('error', event => failures.push('excepción no controlada: ' + String(event.error ?? event.message)));
    let exited = 0;
    const status = () => document.querySelector('[role=status]')?.textContent ?? '';
    const empty = () => document.body.textContent.includes('No hay plantillas');
    const retry = () => [...document.querySelectorAll('button')].find(b => b.textContent.includes('Volver a comprobar'));
    const writer = () => document.querySelector('[data-proposal="writer"]')?.closest('.card').querySelector('.primary');
    const available = { templates: [
      { id: 'assistant', name: 'Coordi', capabilities: [] },
      { id: 'writer', name: 'Redactor', capabilities: [] },
    ] };
    let catalog = Promise.withResolvers();
    api.listTemplates = () => catalog.promise;
    let bots = [];
    api.listBots = async () => [...bots];
    api.createBot = async spec => {
      const bot = { ...spec, id: 'bot-' + bots.length };
      bots.push(bot);
      return bot;
    };
    mount(TeamSetup, { target: document.body, props: { onExit() { exited++; } } });
    await settle();
    expect(/Cargando/.test(status()) && !empty() && retry().disabled, 'carga sin aviso');
    catalog.resolve({ templates: [] });
    await settle();
    expect(empty() && status().includes('Volver a comprobar') && !retry().disabled, 'vacío sin siguiente paso');
    store.connected = false;
    await settle();
    expect(!empty() && /conexión/.test(status()) && retry().disabled, 'vacío durante el corte');

    catalog = Promise.withResolvers();
    store.connected = true;
    await settle();
    catalog.reject(Error('fallo simulado'));
    await settle();
    expect(!empty() && status().includes('No se pudo comprobar') && !retry().disabled, 'error sin reintento');
    catalog = Promise.withResolvers();
    retry().click();
    await settle();
    expect(/Cargando/.test(status()) && !empty(), 'error anterior durante el reintento');
    catalog.resolve(available);
    await settle();

    // La lectura previa al alta termina después de cambiar de conexión.
    async function reconnect(templates, other) {
      const before = Promise.withResolvers();
      api.listBots = () => before.promise;
      writer().focus();
      writer().click();
      await settle();
      store.connected = false;
      await settle();
      api.listBots = async () => [...bots];
      api.listTemplates = async () => templates;
      store.connected = true;
      await settle();
      expect(/comprobando/i.test(status()) && retry().disabled && !bots.length, 'reconexión sin espera');
      other?.focus();
      before.resolve([]);
      await settle();
    }

    const outside = document.body.appendChild(document.createElement('button'));
    for (const other of [undefined, outside]) {
      await reconnect({ templates: [available.templates[0]] }, other);
      const coordi = document.querySelector('[data-proposal="assistant"]')?.closest('.card').querySelector('.primary');
      expect(!writer() && coordi?.textContent.includes('Coordi') && !coordi.matches(':disabled')
        && !bots.length, 'propuesta restante incorrecta');
      expect(/Redactor.*no está disponible/.test(status()), 'desaparición sin explicar');
      expect(document.activeElement === (other ?? coordi), 'foco perdido o robado');
      api.listTemplates = async () => available;
      retry().click();
      await settle();
      expect(!status().includes('Redactor'), 'selección interrumpida obsoleta');
    }
    outside.remove();
    await reconnect(available);
    expect(!bots.length && status().includes('Añadir Redactor al equipo'), 'no se recuperó la elección');
    const add = writer();
    add?.click();
    add?.click();
    await settle();
    expect(bots.length === 1 && bots[0].template === 'writer' && !writer()
      && document.querySelectorAll('[data-bot="bot-0"]').length === 1, 'selección o alta incorrecta');
    const exits = () => [...document.querySelectorAll('button')].filter(b => b.textContent.trim() === 'Continuar al chat');
    const next = document.querySelector('.next-action button.primary');
    expect(next && exits().length === 1 && document.activeElement === next, 'alta sin acción enfocada junto a la ficha');
    // Sin conexión, las propuestas se deshabilitan, pero la salida sigue en la ficha y operable:
    // no cambia de nodo, así que no hay salto ni foco que recolocar (#128).
    store.connected = false;
    await settle();
    const offline = exits();
    expect(offline.length === 1 && offline[0] === next && !offline[0].disabled, 'sin salida al chat en la ficha durante el corte');
    expect(document.activeElement === next, 'foco perdido durante el corte');
    const coordiAdd = document.querySelector('[data-proposal="assistant"]')?.closest('.card').querySelector('.primary');
    expect(!coordiAdd || coordiAdd.disabled, 'propuesta disponible sin conexión');
    store.connected = true;
    await settle();
    const back = document.querySelector('.next-action button.primary');
    expect(back === next && exits().length === 1 && !back.disabled && document.activeElement === back,
      'foco perdido al reconectar');
    // Si la persona ha llevado el foco a otro sitio (Menú, Ajustes…), no se le quita.
    const elsewhere = document.body.appendChild(document.createElement('button'));
    elsewhere.focus();
    store.connected = false;
    await settle();
    expect(document.activeElement === elsewhere, 'foco robado durante el corte');
    store.connected = true;
    await settle();
    expect(document.activeElement === elsewhere, 'foco robado al reconectar');
    elsewhere.remove();
    document.querySelector('.next-action button.primary')?.focus();
    // Segundo corte con el foco en la salida: sigue en la ficha y activarla (como con Intro) abre el chat una vez.
    store.connected = false;
    await settle();
    const focused = document.activeElement;
    expect(focused === exits()[0] && focused.closest('.next-action') && !focused.disabled, 'foco perdido tras un segundo corte');
    focused?.click();
    expect(exited === 1 && bots.length === 1, 'la salida durante el corte no abre el chat o duplica el alta');
    if (failures.length) throw Error(failures.join(', '));
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'first-use-team-templates', enforce: 'pre',
    load(id) {
      if (id.endsWith('/tests/first-use-team-templates.test.ts')) return entry;
      if (id.endsWith('/AgentEditor.svelte')) return '<p>Editor</p>';
      if (id.endsWith('/store.svelte.ts')) return 'export const store = $state({ connected: true, bots: [], stateOf: () => "idle" });';
      if (id.endsWith('/api.ts')) return `
        export const api = {
          status: async () => ({ default_engine: 'claude' }),
          permissionMode: async () => ({ global: 'auto', effective: 'auto' }),
        };
        export async function onDaemonEvent() { return () => {}; }
      `;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/first-use-team-templates.test.ts', formats: ['iife'], name: 'Team' },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;

for (const width of [480, 1280]) {
  test(`Recuperación de plantillas del primer equipo a ${width} px`, async t => {
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body></body>', { runScripts: 'outside-only' });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;
      await dom.window.eval(script + '\nTeam.check()');
      return;
    }
    const dir = await mkdtemp(join(tmpdir(), 'team-templates-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, 'team.js'), script);
    const page = join(dir, 'index.html');
    const frame = `<!doctype html><style>${css}</style><body><script src="team.js"></script>
      <script>Team.check().then(() => parent.document.title = 'ok ' + innerWidth,
        error => parent.document.title = String(error));</script>`;
    await writeFile(page, `<!doctype html><meta charset="utf-8">
      <iframe width="${width}" height="800" srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`);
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
