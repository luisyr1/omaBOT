// «Continuar al chat» no salta al cortarse y volver la conexión tras la primera alta (#128).
// Recorre la galería ficticia del equipo en Chromium a 480×800 y 1280×800 sin forzar el
// desplazamiento: mide la vista y la posición del botón, el foco (también en Menú o Ajustes) y
// que Intro o un clic abran el chat una sola vez sin repetir el alta. Con
// OMABOT_TEAM_CUT_CAPTURE=<carpeta> guarda las medidas y una captura de cada paso.
import assert from 'node:assert/strict';
import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const captureDir = process.env.OMABOT_TEAM_CUT_CAPTURE;

/** Foto del paso: desplazamiento de todo lo que se desplaza, botón de salida y foco. */
const MEASURE = `
  const exits = [...document.querySelectorAll('button')]
    .filter((b) => b.textContent.trim() === 'Continuar al chat' && b.checkVisibility());
  const exit = exits[0];
  const rect = exit?.getBoundingClientRect();
  const scrolled = [document.scrollingElement, ...document.querySelectorAll('*')]
    .filter((el) => el && el.scrollTop > 0).map((el) => ({ el: el.tagName.toLowerCase() + (el.className && typeof el.className === 'string' ? '.' + el.className.trim().split(/\\s+/).join('.') : ''), top: Math.round(el.scrollTop) }));
  const active = document.activeElement;
  return {
    scroll: scrolled.reduce((sum, { top }) => sum + top, 0), scrolled,
    exits: exits.length,
    // Alto de las fichas y margen que queda por debajo en el contenedor que se desplaza.
    group: Math.round(document.querySelector('fieldset')?.getBoundingClientRect().height ?? 0),
    below: (() => { const s = document.querySelector('fieldset')?.closest('.layout, section.content');
      return s ? Math.round(s.scrollHeight - s.clientHeight - s.scrollTop) : null; })(),
    top: rect ? Math.round(rect.top) : null,
    inView: !!rect && rect.top >= 0 && rect.bottom <= innerHeight,
    where: exit ? (exit.closest('.next-action') ? 'ficha' : exit.closest('footer') ? 'pie' : 'otro') : null,
    disabled: exit?.disabled ?? null,
    focus: active === exit ? 'salida' : (active?.getAttribute('aria-label') || active?.textContent?.trim() || active?.tagName || '').slice(0, 40),
    focusVisible: !!exit && active === exit && exit.matches(':focus-visible'),
    connected: window.__gallery.isConnected(),
    offline: document.body.innerText.includes('Sin conexión.'),
    settled: !document.querySelector('fieldset')?.disabled || !window.__gallery.isConnected(),
    view: window.__gallery.view().kind,
    created: [...window.__gallery.created],
    activations: window.__exitActivations ?? 0,
  };
`;

for (const [width, height] of [[480, 800], [1280, 800]] as const) {
  for (const activation of ['intro', 'clic'] as const) {
    test(`«Continuar al chat» sigue en su sitio tras un corte a ${width}×${height} (${activation})`, async (t) => {
      if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
        || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
        t.skip('Chromium y ChromeDriver no están instalados');
        return;
      }
      const cacheDir = await mkdtemp(join(tmpdir(), 'ob-cut-'));
      t.after(() => rm(cacheDir, { recursive: true, force: true }));
      const vite = await createServer({
        cacheDir, logLevel: 'error',
        server: { host: '127.0.0.1', port: 0, strictPort: false },
        optimizeDeps: { noDiscovery: true, include: [] },
      });
      let driver: ChildProcess | undefined;
      // Cierra la sesión WebDriver (y con ella Chromium) antes de parar ChromeDriver.
      let closeSession: () => Promise<void> = async () => {};
      const steps: Record<string, unknown>[] = [];
      const label = `${width}x${height}-${activation}`;
      try {
        try {
          await vite.listen();
        } catch (error) {
          if ((error as NodeJS.ErrnoException).code === 'EPERM') {
            t.skip('El entorno bloquea el puerto local que necesita la prueba de navegador');
            return;
          }
          throw error;
        }
        const appPort = (vite.httpServer?.address() as { port: number }).port;
        const driverPort = await freePort();
        driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
        const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
          const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, {
            method, headers: { 'content-type': 'application/json' },
            ...(body === undefined ? {} : { body: JSON.stringify(body) }),
          });
          const result = await response.json() as { value?: any };
          if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
          return result.value;
        };
        await waitUntil(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } });
        const { sessionId } = await wd('POST', '/session', {
          capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
            args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', `--user-data-dir=${cacheDir}/perfil`],
          } } },
        });
        closeSession = () => withTimeout(wd('DELETE', `/session/${sessionId}`), 5_000).catch(() => {});
        const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${sessionId}${route}`, body);
        const run = (script: string) => command('POST', '/execute/sync', { script, args: [] });
        await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride',
          params: { width, height, deviceScaleFactor: 1, mobile: false } });
        await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/team-gallery.html?screen=team&state=solo` });
        await waitUntil(() => run('return document.documentElement.dataset.galleryReady === "true"'));
        // Cuenta cada activación real del botón (Intro en un botón también llega como clic).
        await run(`window.__exitActivations = 0; document.addEventListener('click', (event) => {
          if (event.target.closest?.('button')?.textContent.trim() === 'Continuar al chat') window.__exitActivations += 1;
        }, true);`);

        const settle = () => new Promise((resolve) => setTimeout(resolve, 400));
        const measure = async (step: string) => {
          await settle();
          const value = await run(MEASURE);
          steps.push({ step, ...value });
          if (captureDir) {
            await mkdir(captureDir, { recursive: true });
            const png = await command('GET', '/screenshot');
            await writeFile(join(captureDir, `${label}-${steps.length}-${step}.png`), Buffer.from(png, 'base64'));
          }
          return value;
        };

        const add = await command('POST', '/element', { using: 'xpath', value: "//button[normalize-space()='Añadir Redactor al equipo']" });
        await command('POST', `/element/${add[ELEMENT]}/click`, {});
        await waitUntil(async () => (await run(MEASURE)).focus === 'salida');
        const afterAdd = await measure('alta');

        await run('window.__gallery.disconnect()');
        await waitUntil(async () => (await run(MEASURE)).offline);
        const firstCut = await measure('primer-corte');
        await run('window.__gallery.reconnect()');
        await waitUntil(async () => { const m = await run(MEASURE); return !m.offline && m.settled && !m.disabled; });
        const firstBack = await measure('reconexion');
        await run('window.__gallery.disconnect()');
        await waitUntil(async () => (await run(MEASURE)).offline);
        const secondCut = await measure('segundo-corte');
        await run('window.__gallery.reconnect()');
        await waitUntil(async () => { const m = await run(MEASURE); return !m.offline && m.settled && !m.disabled; });
        const secondBack = await measure('segunda-reconexion');

        // Con el foco en Menú (480) o Ajustes (1280), cortar y volver no se lo quita.
        const other = width <= 720 ? 'button.nav-toggle' : 'nav.rail button[aria-label^="Ajustes"]';
        await run(`document.querySelector('${other}').focus({ preventScroll: true })`);
        const otherName = (await run(MEASURE)).focus;
        await run('window.__gallery.disconnect()');
        await waitUntil(async () => (await run(MEASURE)).offline);
        const otherCut = await measure('corte-con-foco-fuera');
        await run('window.__gallery.reconnect()');
        await waitUntil(async () => { const m = await run(MEASURE); return !m.offline && m.settled && !m.disabled; });
        const otherBack = await measure('reconexion-con-foco-fuera');

        // Vuelve a la salida sin desplazar y la activa como la persona.
        await run(`[...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Continuar al chat')
          .focus({ preventScroll: true })`);
        const beforeExit = await measure('antes-de-salir');
        if (activation === 'intro') {
          await command('POST', '/actions', { actions: [{ type: 'key', id: 'teclado', actions: [
            { type: 'keyDown', value: '' }, { type: 'keyUp', value: '' }] }] });
        } else {
          const exit = await command('POST', '/element', { using: 'xpath', value: "//button[normalize-space()='Continuar al chat']" });
          await command('POST', `/element/${exit[ELEMENT]}/click`, {});
        }
        await waitUntil(async () => (await run(MEASURE)).view === 'chat');
        const done = await measure('chat');

        for (const [step, value] of Object.entries({ firstCut, firstBack, secondCut, secondBack })) {
          assert.equal(value.exits, 1, `${step}: una sola salida visible`);
          assert.equal(value.where, 'ficha', `${step}: la salida sigue junto a la ficha`);
          assert.equal(value.disabled, false, `${step}: la salida se puede pulsar`);
          assert.equal(value.focus, 'salida', `${step}: la salida conserva el foco`);
          assert.ok(value.focusVisible && value.inView, `${step}: el foco se ve`);
          assert.ok(Math.abs(value.top - afterAdd.top) <= 1, `${step}: el botón se movió ${value.top - afterAdd.top} px`);
          // La vista solo compensa lo que encogen las fichas de encima (antes saltaba ~1000 px al pie).
          assert.ok(Math.abs(value.scroll - afterAdd.scroll) <= 120, `${step}: la vista se desplazó ${value.scroll - afterAdd.scroll} px`);
        }
        for (const [step, value] of Object.entries({ otherCut, otherBack })) {
          assert.equal(value.focus, otherName, `${step}: se robó el foco a ${otherName}`);
          assert.ok(Math.abs(value.top - afterAdd.top) <= 1, `${step}: el botón se movió ${value.top - afterAdd.top} px`);
        }
        assert.equal(beforeExit.focus, 'salida');
        assert.equal(done.activations, 1, 'la salida se activó más de una vez');
        assert.deepEqual(done.created, ['bot-writer'], 'el alta se repitió');
        await settle();
        const later = await run(MEASURE);
        assert.equal(later.activations, 1, 'la salida se activó más de una vez');
        assert.equal(later.view, 'chat');
      } finally {
        // Orden: sesión, después ChromeDriver (con límite y esperando a que termine), después Vite.
        // Va primero para que un fallo al guardar las medidas no deje Chromium vivo.
        await closeSession();
        if (driver) await stopDriver(driver);
        await vite.close();
        if (captureDir) await writeFile(join(captureDir, `${label}.json`), JSON.stringify(steps, null, 2) + '\n');
      }
    });
  }
}

/** Espera a que la promesa termine como mucho `ms` milisegundos; si no, la rechaza. */
function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T> {
  let timer: NodeJS.Timeout | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error('Tiempo de espera agotado')), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

/** Para ChromeDriver y espera a que el proceso termine; si no sale a tiempo, lo mata a la fuerza. */
async function stopDriver(driver: ChildProcess, ms = 5_000): Promise<void> {
  if (driver.exitCode !== null || driver.signalCode !== null) return;
  const exited = new Promise<void>((resolve) => driver.once('exit', () => resolve()));
  driver.kill('SIGTERM');
  const gone = await withTimeout(exited.then(() => true), ms).catch(() => false);
  if (!gone) driver.kill('SIGKILL');
  await exited;
}

async function waitUntil<T>(probe: () => Promise<T>, timeout = 10_000): Promise<T> {
  const deadline = Date.now() + timeout;
  let last: T;
  do {
    last = await probe();
    if (last) return last;
    await new Promise((resolve) => setTimeout(resolve, 50));
  } while (Date.now() < deadline);
  throw new Error('Tiempo de espera agotado');
}

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const address = server.address() as { port: number };
  await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  return address.port;
}
