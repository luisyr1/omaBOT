// Tab en el chat rápido con teclado real (#128). Abre la galería ficticia del chat rápido en
// Chromium a 480×800 y 1280×800 y, con teclas reales de WebDriver, sin focus() ni clics:
// - Un destino (carencia de la revisión 977 de #1044): escribe en el editor (que recibe el foco
//   del propio componente), llega a «Enviar» con Tab, vuelve con Mayús+Tab, regresa con Tab y lo
//   activa con Intro. Comprueba el foco en cada paso y un único envío.
// - Dos destinos, Faro y Nube (#1051): Tab y Mayús+Tab solo navegan y conservan el borrador y el
//   destinatario, Intro envía una vez al canal de Faro, y solo el botón del otro bot, alcanzado y
//   activado con el teclado, cambia a Nube.
// Con OMABOT_QUICK_TAB_CAPTURE=<carpeta> guarda las medidas y una captura de cada paso.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { createServer } from './vite-server.ts';

const captureDir = process.env.OMABOT_QUICK_TAB_CAPTURE;
/** Códigos de tecla de WebDriver (Tab, Mayús, Intro). */
const KEY = { tab: '', shift: '', enter: '' };
const DRAFT = 'Hola Faro, prueba de teclado';
const DRAFT_NUBE = 'Hola Nube, elegida con su botón';

/** Foto del paso: dónde está el foco y cómo está «Enviar». */
const MEASURE = `
  const send = [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Enviar');
  const input = document.querySelector('textarea');
  const active = document.activeElement;
  const rect = send?.getBoundingClientRect();
  return {
    focus: active === send ? 'enviar' : active === input ? 'editor'
      : (active?.textContent?.trim() || active?.tagName || '').slice(0, 40),
    focusVisible: !!active && active !== document.body && active.matches(':focus-visible'),
    sendDisabled: send?.disabled ?? null,
    sendTabIndex: send?.tabIndex ?? null,
    sendInView: !!rect && rect.width > 0 && rect.top >= 0 && rect.bottom <= innerHeight
      && rect.left >= 0 && rect.right <= innerWidth,
    draft: input?.value ?? null,
    recipient: document.querySelector('.names strong')?.textContent ?? null,
    sends: window.__quick.sends.map(({ channel, text }) => ({ channel, text })),
    activations: window.__sendActivations ?? 0,
  };
`;

type Measure = {
  focus: string; focusVisible: boolean; sendDisabled: boolean | null; sendInView: boolean;
  draft: string | null; recipient: string | null; sends: { channel: string; text: string }[];
  activations: number;
};

for (const [width, height] of [[480, 800], [1280, 800]] as const) {
  test(`Chat rápido a ${width}×${height}: Tab llega a «Enviar» y lo activa una vez`, async (t) => {
    const ui = await openBrowser(t, width, height, 'un-destino');
    if (!ui) return;
    const { open, measure, press, type, run } = ui;

    await open(1);
    const ready = await measure('listo');
    assert.equal(ready.focus, 'editor', 'el chat rápido abre con el foco en el editor');
    await type(DRAFT);
    const written = await measure('texto-escrito');
    assert.equal(written.draft, DRAFT, 'el texto se escribe con el teclado');
    assert.equal(written.sendDisabled, false, '«Enviar» se habilita con texto listo');

    await press(KEY.tab);
    const forward = await measure('tab');
    assert.equal(forward.focus, 'enviar', `Tab desde el editor llega a «Enviar» (foco en ${forward.focus})`);
    assert.ok(forward.focusVisible && forward.sendInView, 'el foco de «Enviar» se ve y el botón está a la vista');
    await press(KEY.shift, KEY.tab);
    const back = await measure('mayus-tab');
    assert.equal(back.focus, 'editor', `Mayús+Tab vuelve al editor (foco en ${back.focus})`);
    assert.equal(back.draft, DRAFT, 'recorrer con Tab no toca el borrador');
    await press(KEY.tab);
    const again = await measure('tab-de-nuevo');
    assert.equal(again.focus, 'enviar', `Tab vuelve a «Enviar» (foco en ${again.focus})`);
    assert.deepEqual(again.sends, [], 'recorrer con Tab no envía nada');

    await press(KEY.enter);
    await waitUntil(async () => (await run(MEASURE)).sends.length > 0);
    await waitUntil(async () => (await run(MEASURE)).draft === '');
    await new Promise((resolve) => setTimeout(resolve, 400));
    const sent = await measure('enviado');
    assert.deepEqual(sent.sends, [{ channel: 'canal-general', text: DRAFT }], 'un único envío al canal de Faro');
    assert.equal(sent.activations, 1, '«Enviar» se activó una sola vez');
    assert.equal(sent.focus, 'editor', `tras enviar, el foco vuelve al editor (foco en ${sent.focus})`);
    assert.equal(sent.recipient, 'Faro', `tras enviar, el destinatario sigue siendo Faro (${sent.recipient})`);
  });

  test(`Chat rápido a ${width}×${height} con Faro y Nube: Tab conserva borrador y destinatario`, async (t) => {
    const ui = await openBrowser(t, width, height, 'dos-destinos');
    if (!ui) return;
    const { open, measure, press, type, run } = ui;
    /** Comprueba que el paso conserva el borrador y el destinatario y no ha enviado nada. */
    const kept = (step: Measure, focus: string, what: string) => {
      assert.equal(step.focus, focus, `${what}: el foco va a ${focus} (está en ${step.focus})`);
      assert.equal(step.recipient, 'Faro', `${what}: el destinatario sigue siendo Faro (${step.recipient})`);
      assert.equal(step.draft, DRAFT, `${what}: el borrador sigue intacto`);
      assert.deepEqual(step.sends, [], `${what}: no se envía nada`);
    };

    await open(2);
    const ready = await measure('listo');
    assert.equal(ready.focus, 'editor', 'el chat rápido abre con el foco en el editor');
    assert.equal(ready.recipient, 'Faro', 'con dos destinos, el chat rápido empieza en Faro');
    await type(DRAFT);
    const written = await measure('texto-escrito');
    assert.equal(written.draft, DRAFT, 'el texto se escribe con el teclado');

    await press(KEY.tab);
    const forward = await measure('tab');
    kept(forward, 'enviar', 'Tab desde el editor');
    assert.ok(forward.focusVisible && forward.sendInView, 'el foco de «Enviar» se ve y el botón está a la vista');
    await press(KEY.shift, KEY.tab);
    kept(await measure('mayus-tab'), 'editor', 'Mayús+Tab desde «Enviar»');
    await press(KEY.shift, KEY.tab);
    kept(await measure('mayus-tab-captura'), 'Añadir captura', 'Mayús+Tab desde el editor');
    await press(KEY.shift, KEY.tab);
    const header = await measure('mayus-tab-cabecera');
    kept(header, 'Abrir en la app Ctrl O', 'Mayús+Tab desde captura');
    assert.ok(header.focusVisible, 'el foco en la cabecera se ve');
    await press(KEY.tab);
    kept(await measure('tab-a-captura'), 'Añadir captura', 'Tab desde la cabecera');
    await press(KEY.tab);
    kept(await measure('tab-al-editor'), 'editor', 'Tab desde la cabecera');

    await press(KEY.enter);
    await waitUntil(async () => (await run(MEASURE)).draft === '');
    await new Promise((resolve) => setTimeout(resolve, 400));
    const sent = await measure('enviado-a-faro');
    assert.deepEqual(sent.sends, [{ channel: 'canal-general', text: DRAFT }], 'Intro envía una sola vez al canal de Faro');
    assert.equal(sent.recipient, 'Faro', `tras enviar, el destinatario sigue siendo Faro (${sent.recipient})`);
    assert.equal(sent.focus, 'editor', `tras enviar, el foco vuelve al editor (foco en ${sent.focus})`);

    // Elegir el otro bot es explícito: su botón de la cabecera, alcanzado y pulsado con el teclado.
    // Cada paso se mide: con el editor vacío, Tab y Mayús+Tab tampoco cambian de bot.
    const afterFaro = [{ channel: 'canal-general', text: DRAFT }];
    /** El paso no ha cambiado de bot, ni ha escrito ni enviado nada más. */
    const still = (step: Measure, focus: string, recipient: string, what: string) => {
      assert.equal(step.focus, focus, `${what}: el foco va a ${focus} (está en ${step.focus})`);
      assert.equal(step.recipient, recipient, `${what}: el destinatario sigue siendo ${recipient} (${step.recipient})`);
      assert.equal(step.draft, '', `${what}: el editor sigue vacío`);
      assert.deepEqual(step.sends, afterFaro, `${what}: no se envía nada más`);
    };
    await press(KEY.shift, KEY.tab);
    still(await measure('vacio-mayus-tab-captura'), 'Añadir captura', 'Faro', 'Mayús+Tab con el editor vacío');
    await press(KEY.shift, KEY.tab);
    still(await measure('vacio-mayus-tab-cabecera'), 'Abrir en la app Ctrl O', 'Faro', 'Mayús+Tab con el editor vacío');
    await press(KEY.shift, KEY.tab);
    const toNube = await measure('boton-nube');
    still(toNube, 'Nube', 'Faro', 'Mayús+Tab hasta el botón de Nube');
    assert.ok(toNube.focusVisible, 'el foco del botón de Nube se ve');
    await press(KEY.enter);
    const chosen = await measure('nube-elegida');
    still(chosen, 'Faro', 'Nube', 'Intro en el botón de Nube (queda con el foco y ofrece volver a Faro)');
    await press(KEY.tab);
    still(await measure('tab-cabecera-con-nube'), 'Abrir en la app Ctrl O', 'Nube', 'Tab desde el botón del otro bot');
    await press(KEY.tab);
    still(await measure('tab-captura-con-nube'), 'Añadir captura', 'Nube', 'Tab desde la cabecera');
    await press(KEY.tab);
    const back = await measure('editor-para-nube');
    still(back, 'editor', 'Nube', 'Tab de vuelta al editor');
    await type(DRAFT_NUBE);
    await press(KEY.enter);
    await waitUntil(async () => (await run(MEASURE)).draft === '');
    await new Promise((resolve) => setTimeout(resolve, 400));
    const sentNube = await measure('enviado-a-nube');
    assert.deepEqual(sentNube.sends, [
      { channel: 'canal-general', text: DRAFT },
      { channel: 'canal-nube', text: DRAFT_NUBE },
    ], 'el segundo mensaje va una sola vez al canal de Nube');
    assert.equal(sentNube.recipient, 'Nube', `tras enviar, el destinatario sigue siendo Nube (${sentNube.recipient})`);
    assert.equal(sentNube.activations, 0, 'Intro en el editor envía sin pasar por «Enviar»');
  });
}

/** Levanta Vite, ChromeDriver y Chromium sin cabeza; `undefined` si la prueba se omite. */
async function openBrowser(t: test.TestContext, width: number, height: number, scenario: string) {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return undefined;
  }
  const cacheDir = await mkdtemp(join(tmpdir(), 'ob-tab-'));
  const vite = await createServer({
    cacheDir, logLevel: 'error',
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  let driver: ReturnType<typeof spawn> | undefined;
  let closeSession = async () => {};
  const label = `${width}x${height}-${scenario}`;
  const steps: Record<string, unknown>[] = [];
  // Pase o falle: guarda las medidas y cierra la sesión, ChromeDriver, Vite y los temporales.
  t.after(async () => {
    if (captureDir) {
      await mkdir(captureDir, { recursive: true });
      await writeFile(join(captureDir, `${label}.json`), JSON.stringify(steps, null, 2) + '\n');
    }
    await closeSession();
    driver?.kill('SIGTERM');
    await vite.close();
    await rm(cacheDir, { recursive: true, force: true });
  });
  try {
    await vite.listen();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'EPERM') {
      t.skip('El entorno bloquea el puerto local que necesita la prueba de navegador');
      return undefined;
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
  closeSession = () => wd('DELETE', `/session/${sessionId}`).catch(() => {});
  const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${sessionId}${route}`, body);
  const run = (script: string): Promise<Measure> => command('POST', '/execute/sync', { script, args: [] });
  /** Pulsaciones reales del teclado de WebDriver (no eventos sintéticos del DOM). */
  const press = (...keys: string[]) => command('POST', '/actions', { actions: [{ type: 'key', id: 'teclado', actions: [
    ...keys.map((value) => ({ type: 'keyDown', value })),
    ...keys.reverse().map((value) => ({ type: 'keyUp', value })),
  ] }] });
  const type = (text: string) => command('POST', '/actions', { actions: [{ type: 'key', id: 'teclado',
    actions: [...text].flatMap((value) => [{ type: 'keyDown', value }, { type: 'keyUp', value }]) }] });
  const measure = async (step: string): Promise<Measure> => {
    const value = await run(MEASURE);
    steps.push({ step, ...value });
    if (captureDir) {
      await mkdir(captureDir, { recursive: true });
      const png = await command('GET', '/screenshot');
      await writeFile(join(captureDir, `${label}-${steps.length}-${step}.png`), Buffer.from(png, 'base64'));
    }
    return value;
  };
  const open = async (targets: 1 | 2) => {
    await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride',
      params: { width, height, deviceScaleFactor: 1, mobile: false } });
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/quick-chat-gallery.html?destinos=${targets}` });
    await waitUntil(() => run('return document.documentElement.dataset.galleryReady === "true"'));
    // Cuenta cada activación real de «Enviar» (Intro en un botón también llega como clic).
    await run(`window.__sendActivations = 0; document.addEventListener('click', (event) => {
      if (event.target.closest?.('button')?.textContent.trim() === 'Enviar') window.__sendActivations += 1;
    }, true);`);
  };
  return { open, measure, press, type, run };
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
