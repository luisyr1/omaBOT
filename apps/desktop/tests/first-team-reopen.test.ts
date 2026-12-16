import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';
import { guideAccess, guideEngine, guideProgress, saveGuideAccess, saveGuideEngine, saveGuideProgress } from '../src/lib/onboarding.ts';

test('completar el equipo conserva la IA y el acceso solo para su Coordi', () => {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  const data = new Map<string, string>();
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
  } });
  try {
    saveGuideEngine('coordi', 'claude');
    saveGuideAccess('coordi', 'claude');
    saveGuideProgress('coordi', 'team');
    saveGuideProgress('coordi', 'complete');
    assert.equal(guideProgress('coordi'), 'complete');
    assert.equal(guideAccess('coordi'), 'claude');
    assert.equal(guideEngine('coordi'), 'claude');
    assert.equal(guideProgress('nuevo'), undefined);
  } finally {
    if (descriptor) Object.defineProperty(globalThis, 'localStorage', descriptor);
    else Reflect.deleteProperty(globalThis, 'localStorage');
  }
});

// Cada iframe carga App, el store y el puente de cero. Solo sobreviven los datos
// del daemon simulado en el padre y el almacenamiento del perfil de Chromium.
const entry = `
  import { mount, unmount } from 'svelte';
  import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
  import App from '../src/App.svelte';
  import '../src/startup.css';
  import { store } from '../src/lib/store.svelte';
  import { guideProgress, guideEngine, guideAccess, saveGuideProgress, saveGuideEngine, saveGuideAccess } from '../src/lib/onboarding';

  export async function run(db, phase) {
    const front = db.bots[0];
    const writer = { id: 'writer', name: 'Redactor', capabilities: ['memory'], group: 'assistant', blurb: 'Escribe textos.' };
    const wait = () => new Promise(resolve => setTimeout(resolve, 10));
    function expect(ok, msg) { if (!ok) throw Error(phase + ' · ' + msg); }
    async function until(fn, msg) {
      for (let n = 0; n < 100; n++) {
        if (fn()) return;
        await wait();
      }
      throw Error(phase + ' · ' + msg);
    }
    const add = () => document.querySelector('[data-proposal="writer"]')?.closest('.card')?.querySelector('button.primary:enabled');
    const card = () => document.querySelectorAll('[data-bot="redactor"]');
    const chat = () => document.querySelector('#msg') && document.querySelector('.welcome')?.textContent.includes('puedo repartir el trabajo con el equipo');
    expect(innerWidth === db.width, 'ancho incorrecto');
    if (phase === 'equipo') {
      // La selección de IA y el acceso ya se recorren en first-task-journey.
      saveGuideEngine(front.id, 'claude');
      saveGuideAccess(front.id, 'claude');
      saveGuideProgress(front.id, 'team');
    }
    mockWindows('main');
    mockIPC(async (cmd, args) => {
      const req = cmd === 'request' ? args.req : { type: cmd };
      switch (req.type) {
        case 'visibility': return true;
        case 'connection': return { state: 'connected', socket: 'simulado' };
        case 'status': return { default_engine: 'claude', bots: db.bots.length, channels: db.channels.length,
          onboarding_bot_id: front.engine === 'default' ? front.id : undefined };
        case 'list_bots': return structuredClone(db.bots);
        case 'list_channels': return structuredClone(db.channels);
        case 'bot_states': return db.bots.map(bot => ({ bot_id: bot.id, state: 'idle' }));
        case 'list_messages': return cmd === 'request' ? { messages: [], active_replies: [] } : [];
        case 'send_message': db.sent++; throw Error('Envío inesperado');
        case 'create_bot': {
          db.created++;
          const bot = { ...req, id: 'redactor', channel_id: 'directo', created_at_ms: 2, mascot_seed: 8 };
          db.bots.push(structuredClone(bot));
          db.channels.push({ id: 'directo', name: 'redactor', bot_id: bot.id, members: [bot.id], created_at_ms: 2 });
          return { bot };
        }
        case 'list_templates': return { templates: [writer] };
        case 'get_permission_mode': return { global: 'auto', effective: 'auto' };
        case 'list_engines': return { default_engine: 'claude', checked_at_ms: 1, engines: [
          { id: 'claude', display_name: 'Claude Code', kind: 'cli', available: true, status: { state: 'ready' },
            models: [], needs_api_key: false, has_api_key: false },
        ] };
        default: if (cmd === 'request') return { tasks: [], items: [], unread: [], snoozes: [], plugins: [],
          questions: [], proposals: [], grants: [], suggestions: [], queue: [], briefs: [], skills: [],
          routines: [], entries: [], reactions: [], dispatches: [], groups: [], review_rules: [] };
      }
    }, { shouldMockEvents: true });
    const app = mount(App, { target: document.getElementById('app') });
    try {
      if (phase === 'nuevo') {
        await until(() => document.querySelector('.guide .engine-card'), 'no se ofrece elegir IA');
        expect(!guideProgress(front.id) && !add() && !chat() && !db.created, 'heredó el progreso');
      } else {
        if (phase === 'equipo') {
          await until(add, 'falta la propuesta de Redactor');
          add().click();
          await until(() => card().length === 1 && !add(), 'alta no confirmada');
          expect(guideProgress(front.id) === 'team', 'se cerró la guía antes de continuar');
        } else {
          if (phase === 'pendiente' || phase === 'ajustes') {
            await until(() => card().length === 1, 'falta la ficha guardada');
            expect(!document.querySelector('[data-proposal="writer"]'), 'se repitió la propuesta');
            if (phase === 'ajustes') {
              // Salir desde la ficha de Ajustes también debe cerrar la guía reanudada.
              if (db.width === 480) document.querySelector('.nav-toggle').click();
              await until(() => !document.querySelector('.rail-item.settings').closest('[inert]'), 'menú bloqueado');
              document.querySelector('.rail-item.settings').click();
              const section = () => [...document.querySelectorAll('.settings nav button')]
                .find(button => button.textContent.includes('Bots y permisos'));
              await until(section, 'falta la sección de bots');
              section().click();
              const row = () => document.querySelector('.settings button[data-target="team"]');
              await until(row, 'falta la entrada del equipo');
              row().click();
              await until(() => document.querySelector('.settings [data-bot="redactor"]'), 'falta Redactor en Ajustes');
              expect(guideProgress(front.id) === 'team' && !add(), 'se cerró la guía antes de continuar desde Ajustes');
            }
            const exit = [...document.querySelectorAll('footer button')].find(b => b.textContent.trim() === 'Continuar al chat');
            expect(exit && !exit.disabled, 'no se puede salir al chat');
            exit.click();
          }
          await until(chat, 'no se recuperó el chat del equipo');
          expect(!document.querySelector('#guide-title, #team-guide-title'), 'se repitió la guía');
          expect(guideProgress(front.id) === 'complete' && guideEngine(front.id) === 'claude' &&
            guideAccess(front.id) === 'claude', 'progreso incompleto');
        }
        expect(db.created === 1 && db.bots.length === 2 && store.bots.length === 2 &&
          store.bots.filter(b => b.name === 'Redactor' && b.template === 'writer' && b.engine === 'claude').length === 1,
          'debe haber una sola alta y un único Redactor');
      }
      await wait();
      expect(db.sent === 0, 'envío automático');
    } finally { await unmount(app); }
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'first-team-reopen', enforce: 'pre',
    load(id) {
      if (id.endsWith('/tests/first-team-reopen.test.ts')) return entry;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/first-team-reopen.test.ts', formats: ['iife'], name: 'Reopen' },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))!.source;

for (const width of [480, 1280]) {
  for (const route of ['pendiente', 'ajustes', 'nuevo']) {
    const fresh = route === 'nuevo';
    const label = fresh ? 'perfil nuevo' : route === 'ajustes' ? 'reapertura desde Ajustes' : 'reapertura';
    test(`Primer equipo · ${label} a ${width} px`, async t => {
      const dir = await mkdtemp(join(tmpdir(), 'omabot-reopen-'));
      t.after(() => rm(dir, { recursive: true, force: true }));
      await writeFile(join(dir, 'app.js'), script);
      await writeFile(join(dir, 'app.css'), css);
      const page = join(dir, 'index.html');
      await writeFile(page, `<!doctype html><meta charset="utf-8"><body><script>
        const db = { width: ${width}, sent: 0, created: 0,
          bots: [{ id: 'coordi', name: 'Coordi', engine: '${fresh ? 'default' : 'claude'}', is_front: true,
            channel_id: 'general', created_at_ms: 1, capabilities: ['coordination'], mascot_seed: 7 }],
          channels: [{ id: 'general', name: 'general', members: [], created_at_ms: 1 }] };
        async function openApp(phase) {
          const frame = document.createElement('iframe');
          frame.width = db.width;
          frame.height = 800;
          const loaded = new Promise(resolve => frame.onload = resolve);
          frame.srcdoc = '<link rel="stylesheet" href="app.css"><div id="app"></div><script src="app.js"><\\/script>';
          document.body.append(frame);
          await loaded;
          await frame.contentWindow.Reopen.run(db, phase);
          frame.remove();
        }
        (async () => {
          for (const phase of ${JSON.stringify(fresh ? ['nuevo'] : ['equipo', route, 'completo'])}) await openApp(phase);
          document.title = 'ok';
        })().catch(error => document.title = String(error));
      </script>`);
      const run = spawnSync('chromium', [
        '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
        '--virtual-time-budget=8000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
      ], { encoding: 'utf8', timeout: 30000 });
      if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
        return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
      }
      assert.equal(run.status, 0, run.stderr);
      assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'ok', run.stdout.slice(0, 500));
    });
  }
}
