import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// La galería con start=guide monta App con el puente simulado y solo Coordi.
// Comprobamos también lo que aún no debe haberse confirmado en cada paso.
const entry = `
  import '../src/app.css';
  import '../e2e/journey-gallery';
  import { api } from '../src/lib/api';
  import { guideEngine, guideAccess, guideProgress } from '../src/lib/onboarding';
  import { store } from '../src/lib/store.svelte';

  export async function check() {
    const journey = window.__journey;
    const id = 'bot-coordi';
    const updates = () => journey.requests.filter(type => type === 'update_bot').length;
    const visible = el => el && !el.closest('[hidden], [inert]')
      && (!el.checkVisibility || el.checkVisibility({ visibilityProperty: true }));
    async function until(find, message) {
      for (let i = 0; i < 100; i++) {
        const el = find();
        if (visible(el)) return el;
        await new Promise(resolve => setTimeout(resolve, 10));
      }
      throw Error(message);
    }
    async function step(title, action, engine, access) {
      await until(() => {
        const heading = document.querySelector('.guide h1');
        return heading?.textContent.trim() === title && heading;
      }, 'Falta la bienvenida en el paso «' + title + '»');
      if (guideEngine(id) !== engine || guideAccess(id) !== access
          || guideProgress(id) !== (engine ? 'engine' : undefined))
        throw Error('Elección o acceso incorrectos en «' + title + '»');
      if (updates() || journey.team.length !== 1 || journey.team[0].engine !== 'default'
          || document.querySelector('#msg, [data-proposal]'))
        throw Error('Se adelantó la configuración en «' + title + '»');
      const button = [...document.querySelectorAll('.guide button:enabled')]
        .find(el => el.textContent.trim() === action);
      const field = document.querySelector('#guide-name');
      if (field) {
        // Sin nombre no sigue: lo pide junto al campo y no guarda nada.
        if (field.value || document.querySelector('.guide').textContent.includes('Coordi')) throw Error('El nombre de serie se cuela en la guía');
        button.click();
        await until(() => document.querySelector('#guide-name-error'), 'No pide el nombre');
        if (updates() || document.activeElement !== field) throw Error('Guardó sin nombre o no llevó al campo');
        field.value = ' Doña  Bruma 🦊 ';
        field.dispatchEvent(new Event('input', { bubbles: true }));
      }
      if (!visible(button)) throw Error('Falta la acción «' + action + '»');
      button.click();
    }
    await step('¿Con qué IA quieres trabajar?', 'Usar esta IA');
    await step('Prepara el acceso', 'Siguiente', 'claude');
    await step('Ponle nombre a tu asistente', 'Abrir el chat', 'claude', 'claude');
    const editor = await until(() => document.querySelector('#msg'), 'No se abrió el chat');
    if (store.current !== 'general' || store.channel?.id !== 'canal-coordi')
      throw Error('Se esperaba #general con Coordi y se abrió #' + store.current);
    if (editor.closest('main')?.querySelector('h1')?.textContent.trim() !== 'Doña Bruma 🦊'
        || store.front?.id !== id || store.activeBot?.id !== id)
      throw Error('Coordi debe ser el bot principal y encabezar el chat activo');
    if (document.querySelector('.guide') || guideProgress(id) !== 'complete'
        || updates() !== 1 || journey.team.length !== 1 || journey.team[0].name !== 'Doña Bruma 🦊'
        || journey.team[0].engine !== 'claude' || journey.sent.length || journey.requests.includes('create_bot'))
      throw Error('Se esperaba solo Coordi con la IA elegida y sin envíos ni altas');
  }

  async function emptyCatalog() {
    const { store } = await import('../src/lib/store.svelte');
    const until = async (find, message) => {
      for (let i = 0; i < 100; i++) {
        const el = find();
        if (el) return el;
        await new Promise(resolve => setTimeout(resolve, 10));
      }
      throw Error(message);
    };
    await until(() => document.querySelector('.guide h1')?.textContent.trim() === '¿Con qué IA quieres trabajar?', 'No se abrió la bienvenida');
    if (document.activeElement !== document.querySelector('.guide h1')) throw Error('El foco inicial no está en el título de la bienvenida');
    await until(() => !store.enginesLoading && store.engines &&
      window.__journey.requests.includes('list_engines'), 'La lectura inicial del catálogo por el puente no terminó');
    const catalog = store.engines;
    if (catalog.engines.length !== 0) {
      throw Error('El catálogo vacío debe llegar por list_engines del puente ficticio: ' + JSON.stringify(catalog));
    }
    const guide = await until(() => {
      const current = document.querySelector('.guide');
      return current?.textContent.includes('Si no tienes ningún motor instalado') ? current : undefined;
    }, 'No se mostró la explicación para instalar un motor tras recibir el catálogo vacío');
    const guideText = guide.textContent ?? '';
    if (!guideText.includes('instrucciones de instalación de su proveedor')
        || !guideText.includes('omaBOT no instala motores por su cuenta')) {
      throw Error('Faltan instrucciones de instalación tras recibir el catálogo vacío: ' + guideText);
    }
    const recheck = [...guide.querySelectorAll('button')]
      .find(button => button.textContent.trim() === 'Volver a comprobar');
    if (!recheck || recheck.disabled) throw Error('Falta la acción «Volver a comprobar» con el catálogo vacío');
    return { store, catalog, until };
  }

  export async function recoveryCheck() {
    const { store, catalog, until } = await emptyCatalog();
    const recheck = await until(() => [...document.querySelectorAll('.guide button')]
      .find(button => button.textContent.trim() === 'Volver a comprobar'), 'Falta «Volver a comprobar»');
    recheck.focus();
    await until(() => !store.enginesLoading, 'La recarga iniciada al enfocar no terminó');
    const login = { id: 'claude', display_name: 'Claude Code', kind: 'cli', available: true,
      status: { state: 'needs_login' }, models: [], has_api_key: false, needs_api_key: false };
    const ready = { ...login, status: { state: 'ready' } };
    const snapshots = [catalog, { ...catalog, engines: [login] }, { ...catalog, engines: [ready] }];
    api.listEngines = async () => snapshots.shift();
    recheck.click();
    await until(() => !store.enginesLoading && (document.querySelector('.guide')?.textContent.includes('La comprobación terminó')
      || document.querySelector('.guide')?.textContent.includes('No se encontró ningún motor')), 'No se explicó el catálogo vacío tras reintentar');
    if (document.activeElement !== recheck) throw Error('El foco no se conservó tras comprobar el catálogo vacío');
    const emptyText = document.querySelector('.guide')?.textContent ?? '';
    if (!emptyText.includes('Esto no significa que falte iniciar sesión')
        || !emptyText.includes('Si no tienes ningún motor instalado')
        || !emptyText.includes('instrucciones de instalación de su proveedor')
        || !emptyText.includes('omaBOT no instala motores por su cuenta')
        || !emptyText.includes('pulsa «Volver a comprobar»')
        || !emptyText.includes('Saltar') || !emptyText.includes('Ajustes → Motores → Modelos')
        || !emptyText.includes('Ajustes → Bots y permisos → Preparar el equipo'))
      throw Error('Faltan instrucciones para distinguir el catálogo vacío y continuar: ' + emptyText);
    if (document.querySelector('.engine-card')) throw Error('Un catálogo vacío se presentó como un motor sin sesión');

    recheck.click();
    const loginCard = await until(() => [...document.querySelectorAll('.engine-card')]
      .find(card => card.textContent.includes('Falta iniciar sesión')), 'No se recuperó el motor que necesita sesión');
    if (!loginCard.textContent.includes('Cómo iniciar sesión') || document.activeElement !== recheck)
      throw Error('No se conservó el foco o la pista de sesión al recuperar el catálogo');

    recheck.click();
    const readyCard = await until(() => [...document.querySelectorAll('.engine-card')]
      .find(card => card.textContent.includes('Lista')), 'No se recuperó el motor listo');
    const use = [...readyCard.querySelectorAll('button')].find(button => button.textContent.trim() === 'Usar esta IA');
    if (!use || document.activeElement !== recheck) throw Error('Falta la elección del motor listo o se perdió el foco');
    use.click();
    await until(() => document.querySelector('.guide h1')?.textContent.trim() === 'Prepara el acceso', 'No se pudo elegir el motor recuperado');
    if (!document.querySelector('.guide')?.textContent.includes('Claude Code')) throw Error('No se muestra la IA recuperada');
  }

  export async function skipRoutesCheck() {
    const { store, catalog, until } = await emptyCatalog();
    api.listEngines = async () => catalog;
    const recheck = await until(() => [...document.querySelectorAll('.guide button')]
      .find(button => button.textContent.trim() === 'Volver a comprobar'), 'Falta «Volver a comprobar»');
    recheck.focus();
    await until(() => !store.enginesLoading, 'La recarga iniciada al enfocar no terminó');
    recheck.click();
    await until(() => !store.enginesLoading && document.querySelector('.guide')?.textContent.includes('Ajustes → General → Retomar la guía'), 'No se explicaron las rutas para continuar');
    const skip = [...document.querySelectorAll('.guide button')].find(button => button.textContent.trim() === 'Saltar');
    if (!skip) throw Error('Falta «Saltar» con el catálogo vacío');
    skip.click();
    await until(() => document.querySelector('#msg'), 'Saltar no abrió el chat con Coordi');
    if (store.view.kind !== 'chat' || guideProgress('bot-coordi') !== 'complete'
        || window.__journey.requests.includes('update_bot'))
      throw Error('Saltar debe abrir el chat y dejar el motor de Coordi sin cambios');

    document.querySelector('[aria-label^="Ajustes"]')?.click();
    await until(() => document.querySelector('.settings nav'), 'No se abrió Ajustes');
    const resume = await until(() => document.querySelector('button.row[data-target="onboarding"]'), 'No se encontró Ajustes → General → Retomar la guía');
    if (!resume.textContent.includes('Retomar la guía')) throw Error('La ruta de retomar la guía no coincide');
    resume.click();
    const guideTitle = await until(() => {
      const heading = document.querySelector('#guide-title');
      return heading?.textContent.trim() === 'Retomar la guía' ? heading : undefined;
    }, 'Retomar la guía no abrió la bienvenida');
    if (document.activeElement !== guideTitle) throw Error('El foco no llegó al título al retomar la guía');
    const openChat = [...document.querySelectorAll('.guide button')]
      .find(button => button.textContent.trim() === 'Abrir chat');
    if (!openChat) throw Error('Falta «Abrir chat» al retomar la guía');
    openChat.click();
    const editor = await until(() => document.querySelector('#msg'), 'Abrir chat no volvió al editor');
    if (document.activeElement !== editor || window.__journey.requests.includes('update_bot'))
      throw Error('Abrir chat debe devolver el foco al editor sin actualizar Coordi');

    document.querySelector('[aria-label^="Ajustes"]')?.click();
    const settingsAfterResume = await until(() => document.querySelector('.settings nav'), 'No se volvió a Ajustes tras retomar la guía');
    const motors = [...settingsAfterResume.querySelectorAll('button')].find(button => button.textContent.includes('Motores'));
    motors?.click();
    const models = await until(() => [...document.querySelectorAll('button.row[data-target="models"]')]
      .find(button => button.textContent.includes('Modelos')), 'No se encontró Ajustes → Motores → Modelos');
    models.click();
    await until(() => store.view.kind === 'models', 'No se abrió Ajustes → Motores → Modelos');

    document.querySelector('[aria-label^="Ajustes"]')?.click();
    const settingsAgain = await until(() => document.querySelector('.settings nav'), 'No se volvió a Ajustes');
    const teamSection = [...settingsAgain.querySelectorAll('button')]
      .find(button => button.textContent.includes('Bots y permisos'));
    teamSection?.click();
    const team = await until(() => [...document.querySelectorAll('button.row[data-target="team"]')]
      .find(button => button.textContent.includes('Preparar el equipo')), 'No se encontró Ajustes → Bots y permisos → Preparar el equipo');
    team.click();
    await until(() => store.view.kind === 'team', 'No se abrió Preparar el equipo');
  }
`;

const bundle = await build({
  logLevel: 'error',
  plugins: [{
    name: 'first-use-welcome', enforce: 'pre',
    load(id) {
      if (id.endsWith('/tests/first-use-welcome.test.ts')) return entry;
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: 'tests/first-use-welcome.test.ts', formats: ['iife'], name: 'Welcome' },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const script = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))!.source;

for (const width of [480, 1280]) {
  const body = '<!doctype html><meta charset="utf-8"><body><div id="app"></div>';
  test(`Bienvenida de la app hasta el chat con Coordi a ${width} px`, async t => {
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM(body, { url: 'https://app.invalid/?start=guide', runScripts: 'outside-only', pretendToBeVisual: true });
      t.after(() => dom.window.close());
      Object.assign(dom.window, {
        innerWidth: width, structuredClone,
        matchMedia: (query: string) => ({
          matches: width <= Number(query.match(/max-width: (\d+)px/)?.[1]),
          addEventListener() {}, removeEventListener() {},
        }),
      });
      dom.window.Element.prototype.getAnimations = () => [];
      dom.window.Element.prototype.scrollTo = () => {};
      await dom.window.eval(script + '\nWelcome.check()');
      return;
    }
    const dir = await mkdtemp(join(tmpdir(), 'omabot-welcome-'));
    t.after(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, 'app.js'), script);
    await writeFile(join(dir, 'app.css'), css);
    await writeFile(join(dir, 'guide.html'), `${body}<link rel="stylesheet" href="app.css">
      <script src="app.js"></script><script>
        Welcome.check().then(() => parent.postMessage('ok ' + innerWidth, '*'),
          error => parent.postMessage(String(error), '*'));
      </script>`);
    const page = join(dir, 'index.html');
    await writeFile(page, `<!doctype html><script>onmessage = event => document.title = event.data;</script>
      <iframe width="${width}" height="800" src="guide.html?start=guide"></iframe>`);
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

  for (const [name, check] of [['recuperación del catálogo y foco', 'recoveryCheck'], ['Saltar y rutas para continuar', 'skipRoutesCheck']]) {
    test(`Bienvenida: ${name} a ${width} px con dobles`, async t => {
      if (process.env.JSDOM === '1') {
        const { JSDOM } = createRequire(import.meta.url)('jsdom');
        const dom = new JSDOM('<!doctype html><meta charset="utf-8"><body><div id="app"></div>', {
          url: 'https://app.invalid/?start=guide&motores=ninguno', runScripts: 'outside-only', pretendToBeVisual: true,
        });
        t.after(() => dom.window.close());
        Object.assign(dom.window, {
          innerWidth: width, structuredClone,
          matchMedia: (query: string) => ({
            matches: width <= Number(query.match(/max-width: (\d+)px/)?.[1]),
            addEventListener() {}, removeEventListener() {},
          }),
        });
        dom.window.Element.prototype.getAnimations = () => [];
        dom.window.Element.prototype.scrollTo = () => {};
        await dom.window.eval(script + `\nWelcome.${check}()`);
        await new Promise(resolve => setTimeout(resolve, 50));
        return;
      }
      const dir = await mkdtemp(join(tmpdir(), 'omabot-welcome-empty-'));
      t.after(() => rm(dir, { recursive: true, force: true }));
      await writeFile(join(dir, 'app.js'), script);
      await writeFile(join(dir, 'app.css'), css);
      await writeFile(join(dir, 'guide.html'), `${body}<link rel="stylesheet" href="app.css">
        <script src="app.js"></script><script>
          Welcome.${check}().then(() => parent.postMessage('ok ' + innerWidth, '*'),
            error => parent.postMessage(String(error), '*'));
        </script>`);
      const page = join(dir, 'index.html');
      await writeFile(page, `<!doctype html><script>onmessage = event => document.title = event.data;</script>
        <iframe width="${width}" height="800" src="guide.html?start=guide&amp;motores=ninguno"></iframe>`);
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
}
