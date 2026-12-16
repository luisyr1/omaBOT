import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// Cada montaje controla por separado el evento, el acuse y la lista estable.
const entry = `
  import { mount, unmount } from 'svelte';
  import TeamSetup from '../src/lib/TeamSetup.svelte';
  import { api } from '../src/lib/api';
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  export async function check() {
    // JSDOM no implementa el desplazamiento; Chromium usa el suyo.
    if (!Element.prototype.scrollIntoView) Element.prototype.scrollIntoView = () => {};
    const errors = [];
    addEventListener('error', event => errors.push(String(event.error ?? event.message)));
    const outside = document.createElement('button');
    outside.textContent = 'Menú';
    for (const scenario of ['evento primero', 'foco movido', 'acuse primero', 'acuse perdido', 'solo lista', 'sin alta', 'cambio de IA']) {
      const lost = scenario === 'acuse perdido' || scenario === 'solo lista';
      const front = { id: 'front', is_front: true, engine: 'claude' };
      let bots = [front], calls = 0, writer;
      const reply = Promise.withResolvers();
      api.listBots = async () => [...bots];
      api.createBot = spec => {
        calls++;
        writer = { ...spec, id: 'writer' };
        if (scenario !== 'sin alta') bots.push(writer);
        return reply.promise;
      };
      const app = mount(TeamSetup, { target: document.body, props: { onExit() {} } });
      const add = () => document.querySelector('.card button.primary:enabled');
      const cards = () => document.querySelectorAll('[data-bot="writer"]').length;
      const status = () => document.querySelector('[role=status]')?.textContent ?? '';
      const expect = (ok, message) => {
        if (!ok) throw Error(scenario + ' · ' + message + ' · ' + status());
      };
      await settle();
      expect(add(), 'falta la propuesta');
      if (scenario === 'cambio de IA') bots = [{ ...front, engine: 'codex' }];
      const button = add();
      button.focus();
      button.click();
      button.click();
      await settle();
      if (scenario === 'cambio de IA') {
        expect(!calls && add() && status().includes('Revisa la IA sugerida'), 'IA sin revisar');
        add().click();
        await settle();
        expect(writer?.engine === 'codex', 'IA anterior');
      }
      expect(calls === 1 && !add(), 'solicitud duplicada o ausente');
      const emit = () => api.emit({ type: 'bot_created', bot: writer });
      if (scenario === 'evento primero' || scenario === 'foco movido' || scenario === 'acuse perdido') {
        emit();
        await settle();
        expect(cards() === 1 && !status(), 'aviso antes del acuse o ficha incorrecta');
      }
      // Con el acuse retenido, la persona se va a otro control: al llegar no se le quita.
      if (scenario === 'foco movido') {
        document.body.append(outside);
        outside.focus();
      }
      if (lost || scenario === 'sin alta') reply.reject(Error('fallo simulado'));
      else reply.resolve(writer);
      await settle();
      if (scenario === 'acuse primero') {
        expect(cards() === 1 && status().includes('ya forma parte'), 'acuse sin confirmar');
        emit();
        await settle();
      }
      expect(calls === 1 && document.querySelectorAll('[role=status]').length === 1, 'solicitudes o avisos');
      if (scenario === 'sin alta') {
        expect(!cards() && add() && status().includes('No se pudo añadir'), 'fallo sin reintento');
      } else {
        expect(cards() === 1 && !document.querySelector('[data-proposal]'), 'ficha incorrecta');
        expect(status().includes(lost ? 'La respuesta se perdió' : 'Redactor ya forma parte'), 'aviso incorrecto');
        const next = document.querySelector('.next-action button.primary');
        const exits = [...document.querySelectorAll('button')].filter(b => b.textContent.trim() === 'Continuar al chat');
        expect(next && exits.length === 1 && exits[0] === next, 'acción de continuar ausente o repetida');
        expect(document.activeElement === (scenario === 'foco movido' ? outside : next), 'foco robado o perdido');
      }
      outside.remove();
      await unmount(app);
    }
    if (errors.length) throw Error('excepciones no controladas: ' + errors.join(' | '));
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'team-create-order', enforce: 'pre',
    load(id) {
      if (id.endsWith('/tests/team-create-order.test.ts')) return entry;
      if (id.endsWith('/AgentEditor.svelte')) return '<p>Editor</p>';
      if (id.endsWith('/store.svelte.ts')) return 'export const store = { connected: true, bots: [], stateOf: () => "idle" };';
      if (id.endsWith('/api.ts')) return `
        export const api = {
          listTemplates: async () => ({ templates: [{ id: 'writer', name: 'Redactor', capabilities: [] }] }),
          status: async () => ({ default_engine: 'claude' }),
          permissionMode: async () => ({ global: 'auto', effective: 'auto' }),
        };
        export async function onDaemonEvent(fn) { api.emit = fn; return () => delete api.emit; }
      `;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/team-create-order.test.ts', formats: ['iife'], name: 'Team' },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;

for (const width of [480, 1280]) {
  test(`Orden de alta de Redactor a ${width} px`, async t => {
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body></body>', { runScripts: 'outside-only' });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;
      await dom.window.eval(script + '\nTeam.check()');
      return;
    }
    const dir = await mkdtemp(join(tmpdir(), 'team-create-'));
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
