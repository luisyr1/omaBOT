import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// Se sustituye únicamente el puente nativo. La guía y la recarga del catálogo son reales.
const entry = `
  import { mockIPC } from '@tauri-apps/api/mocks';
  import { createClassComponent } from 'svelte/legacy';
  import Onboarding from '../src/lib/Onboarding.svelte';
  import { store } from '../src/lib/store.svelte';
  import '../src/app.css';

  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const expect = (ok, message) => { if (!ok) throw Error(message); };
  const button = label => [...document.querySelectorAll('button')].find(b => b.innerText.trim() === label);
  const visible = (el, text) => el?.checkVisibility() && el.innerText.includes(text);
  function focused(el) {
    expect(el && el === document.activeElement, 'Foco perdido en ' + el?.innerText);
    const rect = el.getBoundingClientRect();
    expect(rect.width && rect.height && rect.left >= 0 && rect.right <= innerWidth &&
      rect.top >= 0 && rect.bottom <= innerHeight, 'Foco fuera de pantalla en ' + el.innerText);
  }

  export async function check() {
    const bot = { id: 'principal', name: 'Coordi', engine: 'default', is_front: true };
    const cli = { id: 'prueba', display_name: 'Ejemplo', kind: 'cli' };
    const calls = [], completed = [];
    let query;
    mockIPC(async (command, args) => {
      const req = command === 'request' ? args.req : { type: command };
      calls.push(req.type);
      if (req.type === 'list_engines') {
        if (!req.refresh) return { engines: [] };
        query = Promise.withResolvers();
        return query.promise;
      }
      if (req.type === 'status') return { onboarding_bot_id: bot.id };
      if (req.type === 'list_bots') return [bot];
      if (req.type === 'update_bot' && req.id === bot.id && req.engine === cli.id)
        return { bot: { ...bot, engine: req.engine } };
      throw Error('Petición inesperada: ' + req.type);
    });

    // Entrar en el iframe antes de que la guía escuche la vuelta a la ventana.
    document.body.tabIndex = -1;
    document.body.focus();
    store.bots = [bot];
    await store.loadEngines(false);
    const guide = createClassComponent({
      component: Onboarding, target: document.body,
      props: { bot, onEngine: savedEngine => guide.$set({ savedEngine }), onComplete: b => completed.push(b) }
    });
    await settle();
    const title = () => document.querySelector('#guide-title');
    focused(title());
    const retry = button('Volver a comprobar');
    expect(visible(document.querySelector('main'), 'No hay datos del catálogo') &&
      !document.querySelector('[role=alert]') && !button('Usar esta IA'), 'Catálogo vacío ambiguo');

    async function refresh() {
      retry.focus();
      focused(retry);
      retry.click();
      retry.click();
      await settle();
      expect(retry.getAttribute('aria-disabled') === 'true' && visible(document.querySelector('[role=status]'), 'Comprobando motores'),
        'Falta el estado de carga');
    }
    await refresh();
    query.reject(Error('DETALLE_FICTICIO'));
    await settle();
    focused(retry);
    expect(visible(document.querySelector('[role=alert]'), 'Volver a comprobar') &&
      !document.body.innerText.includes('DETALLE_FICTICIO') && !button('Usar esta IA'), 'Error sin recuperación');

    await refresh();
    query.resolve({ engines: [{ ...cli, status: { state: 'not_installed' },
      install: { action: 'install', command: 'ORDEN_FICTICIA' } }] });
    await settle();
    const help = document.querySelector('.guide-help');
    expect(visible(help, 'sin reiniciar') && visible(help, 'Con una sola IA basta') && visible(help, 'terminal') && !button('Usar esta IA') &&
      !document.querySelector('[role=alert]'), 'Faltan instrucciones de instalación');
    const summary = document.querySelector('.engine-details summary');
    expect(visible(summary, 'Cómo instalarla'), 'Instrucciones inaccesibles');
    // La primera tarjeta llega desplegada sin IA lista: la orden se ve sin pulsar el resumen.
    expect(visible(document.querySelector('code'), 'ORDEN_FICTICIA'), 'Orden oculta');

    await refresh();
    // Se retira el control que el usuario estaba consultando durante la recarga.
    summary.focus();
    focused(summary);
    query.resolve({ engines: [{ ...cli, available: true, status: { state: 'ready' } }] });
    await settle();
    focused(title());
    expect(visible(document.querySelector('[role=status]'), 'Ejemplo ya se puede elegir'), 'Sin anuncio del cambio');
    button('Usar esta IA').click();
    await settle();
    focused(title());
    expect(!document.querySelector('input[type=password]'), 'Se pidió una clave para la CLI');
    button('Siguiente').click();
    await settle();
    focused(title());
    const finish = button('Abrir el chat');
    finish.click();
    finish.click();
    await settle();
    expect(completed.length === 1 && completed[0].id === bot.id && completed[0].engine === cli.id,
      'Finalización incorrecta');
    const expected = [...Array(4).fill('list_engines'), 'status', 'list_bots', 'update_bot'];
    expect(calls.join() === expected.join(),
      'Peticiones inesperadas o duplicadas: ' + calls);
    guide.$destroy();
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'first-engine-empty', enforce: 'pre',
    load(id) { if (id.endsWith('/tests/first-engine-empty.test.ts')) return entry; },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/first-engine-empty.test.ts', formats: ['iife'], name: 'Welcome' },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;

for (const width of [480, 1280]) {
  test(`Bienvenida sin motores, fallo temporal y recuperación a ${width} px`, async t => {
    const dir = await mkdtemp(join(tmpdir(), 'first-engine-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, 'welcome.js'), script);
    const page = join(dir, 'index.html');
    const frame = `<!doctype html><style>${css} body { display: grid; }</style><body><script src="welcome.js"></script>
      <script>Welcome.check().then(() => parent.document.title = 'ok ' + innerWidth,
        error => parent.document.title = String(error));</script>`;
    await writeFile(page, `<!doctype html><meta charset="utf-8">
      <iframe width="${width}" height="800" srcdoc="${frame.replaceAll('&', '&amp;').replaceAll('"', '&quot;')}"></iframe>`);
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
    ], { encoding: 'utf8', timeout: 30000, maxBuffer: 4 * 1024 * 1024 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    }
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'ok ' + width);
  });
}
