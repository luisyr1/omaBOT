import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer as createNetServer } from 'node:net';
import { mkdir, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

// Las mascotas de verdad en un navegador: que se dejen tocar sin estorbar a lo que las contiene.
test('mascotas: responden a la mano, no roban clics y se quedan quietas cuando toca', async (t) => {
  for (const binary of ['chromedriver', 'chromium']) {
    const { error, status } = spawnSync(binary, ['--version'], { stdio: 'ignore' });
    if ((error as NodeJS.ErrnoException | undefined)?.code === 'ENOENT') {
      t.skip(`Galería de mascotas omitida porque falta ${binary} en PATH`);
      return;
    }
    if (error) throw error;
    assert.equal(status, 0, `Falló ${binary} --version`);
  }
  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  let driver: ReturnType<typeof spawn> | undefined;
  let end: (() => Promise<unknown>) | undefined;
  try {
    try {
      await vite.listen();
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') {
        if (process.env.CI) throw error;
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
        method,
        headers: { 'content-type': 'application/json' },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await until(async () => {
      try { return (await wd('GET', '/status')).ready; } catch { return false; }
    });
    const { sessionId } = await wd('POST', '/session', {
      capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
        args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--force-device-scale-factor=1', '--window-size=1900,1000'],
      } } },
    });
    end = () => wd('DELETE', `/session/${sessionId}`);
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${sessionId}${route}`, body);
    const run = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const pointer = (actions: unknown[]) => command('POST', '/actions', {
      actions: [{ type: 'pointer', id: 'raton', parameters: { pointerType: 'mouse' }, actions }],
    });
    const move = (x: number, y: number, duration = 0) => ({ type: 'pointerMove', origin: 'viewport', x: Math.round(x), y: Math.round(y), duration });
    const [down, up] = [{ type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 }];
    const center = (selector: string): Promise<[number, number]> => run(
      `const el = document.querySelector(${JSON.stringify(selector)}); el.scrollIntoView({ block: 'center' });
       const r = el.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]`);
    // Escrituras del cuerpo de una mascota durante `ms`.
    const writes = (selector: string, ms: number) => command('POST', '/execute/async', { args: [], script: `
      const done = arguments[arguments.length - 1];
      let n = 0;
      const o = new MutationObserver((l) => (n += l.length));
      o.observe(document.querySelector(${JSON.stringify(selector)}), { attributes: true, subtree: true });
      setTimeout(() => { o.disconnect(); done(n); }, ${ms});` });
    const height = (selector: string): Promise<number> => run(`return document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect().height`);
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/mascot-gallery.html?v=viva` });
    await until(() => run('return !!document.querySelector(".holder svg .eyes path[d]")'));

    // Viva: se mueve. Quieta: nada, hasta que se le pasa el ratón; y luego vuelve a parar.
    const still = '.pet svg';
    // Con la máquina cargada puede tardar en arrancar: se espera a verla moverse.
    await until(async () => await writes('figure svg', 600) > 5);
    assert.equal(await writes(still, 600), 0, 'la quieta no gasta nada');
    const [sx, sy] = await center(still);
    await pointer([move(sx, sy)]);
    assert.ok(await writes(still, 400) > 5, 'despierta al pasar por encima');
    await pointer([move(2, 2)]);
    await until(async () => await writes(still, 400) === 0);

    // Un clic sobre la mascota llega al botón que la contiene.
    const [hx, hy] = await center('.holder svg');
    await pointer([move(hx, hy), down, up]);
    assert.equal(await run('return document.title'), 'clic');

    // Cogerla la estira hacia la mano; al soltarla vuelve, sin dejar texto seleccionado.
    const body = '.pet svg .eyes';
    const [px, py] = await center(still);
    const rest = await run(`return document.querySelector('${body}').getBoundingClientRect().top`);
    await pointer([move(px, py), down, move(px + 40, py - 90, 120), { type: 'pause', duration: 400 }]);
    const pulled = await run(`return document.querySelector('${body}').getBoundingClientRect().top`);
    assert.ok(pulled < rest - 15, `sube con la mano (${rest} → ${pulled})`);
    await pointer([up, move(2, 2)]);
    await until(async () => await writes(still, 400) === 0);
    const back = await run(`return document.querySelector('${body}').getBoundingClientRect().top`);
    assert.ok(Math.abs(back - rest) < 1.5, `vuelve a su sitio (${rest} → ${back})`);
    assert.equal(await run('return getSelection().toString()'), '');

    // Con el teclado, el foco también la despierta.
    await run('document.activeElement.blur(); document.querySelector(".pet").focus()');
    assert.ok(await writes(still, 300) > 3);

    // Movimiento reducido, en caliente: todas quietas y con la postura de su estado.
    await command('POST', '/goog/cdp/execute', {
      cmd: 'Emulation.setEmulatedMedia', params: { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] },
    });
    await until(() => run('return matchMedia("(prefers-reduced-motion: reduce)").matches'));
    await pointer([move(sx, sy), down, up]);
    assert.equal(await writes('.flow', 600), 0);
    assert.ok(await height('figure svg') > 0);

    // Captura de formas y materiales en reposo; la subida en CI depende de las herramientas e2e.
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/mascot-gallery.html?v=formas` });
    await until(() => run(`const figures = [...document.querySelectorAll('.grid figure svg')];
      return figures.length === 48 && figures.every((svg) => svg.querySelector('.eyes path[d]'));`));
    await run(`document.documentElement.style.setProperty('scroll-behavior', 'auto');
      const style = document.createElement('style');
      style.textContent = '* { animation: none !important; transition: none !important; caret-color: transparent !important; } figcaption { font-family: "Inter Variable", sans-serif !important; }';
      document.head.append(style);
      window.scrollTo(0, 0);`);
    const painted = await command('POST', '/execute/async', { args: [], script: `
      const done = arguments[arguments.length - 1];
      const timer = setTimeout(() => done(false), 10000);
      document.fonts.load('12px "Inter Variable"').then((fonts) => {
        if (!fonts.length) throw new Error('No se cargó Inter');
        return document.fonts.ready;
      }).then(() => {
        requestAnimationFrame(() => requestAnimationFrame(() => { clearTimeout(timer); done(true); }));
      }).catch(() => { clearTimeout(timer); done(false); });` });
    assert.equal(painted, true, 'la fuente y el pintado de la galería deben estar listos');
    const captureDir = process.env.OMABOT_MASCOT_GALLERY_CAPTURES
      ?? resolve(process.cwd(), '../../target/desktop-e2e-artifacts');
    await mkdir(captureDir, { recursive: true });
    const screenshot = await command('POST', '/goog/cdp/execute', {
      cmd: 'Page.captureScreenshot', params: { format: 'png', captureBeyondViewport: true },
    });
    await writeFile(resolve(captureDir, 'mascotas-galeria.png'), Buffer.from(screenshot.data, 'base64'));
  } finally {
    await end?.().catch(() => {});
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const { port } = server.address() as { port: number };
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return port;
}

async function until(probe: () => Promise<unknown>) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    if (await probe()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error('Se agotó la espera');
}
