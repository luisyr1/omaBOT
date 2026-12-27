// Chat real con equipo ficticio. Se simula la entrega del tema, sin Tauri ni Omarchy.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import test from 'node:test';
import { createServer } from './vite-server.ts';

const missing = ['chromedriver', 'chromium'].find((bin) =>
  spawnSync(bin, ['--version'], { stdio: 'ignore' }).status !== 0);

test('Chat cambia de tema y recupera Omarchy sin recargar', {
  skip: missing ? `Falta ${missing}` : false,
}, async (t) => {
  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(() => vite.close());
  try {
    await vite.listen();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
    return t.skip('El entorno bloquea el puerto local');
  }
  const driver = spawn('chromedriver', ['--port=0', '--allowed-ips=127.0.0.1'], { stdio: ['ignore', 'pipe', 'ignore'] });
  let base = '';
  async function request(method: string, route: string, body?: unknown) {
    const response = await fetch(base + route, {
      method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
    });
    const { value } = await response.json() as { value: any };
    if (!response.ok) throw new Error(value?.message ?? `WebDriver devolvió ${response.status}`);
    return value;
  }
  let session = '';
  t.after(async () => {
    try { if (session) await request('DELETE', session); }
    finally { driver.kill(); }
  });
  for await (const line of createInterface({ input: driver.stdout! })) {
    const port = line.match(/started successfully on port (\d+)/)?.[1];
    if (port) { base = `http://127.0.0.1:${port}/session`; break; }
  }
  assert.ok(base, 'ChromeDriver no arrancó');
  const { sessionId } = await request('POST', '', { capabilities: { alwaysMatch: {
    browserName: 'chrome', 'goog:chromeOptions': { args: [
      '--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1280,860',
    ] },
  } } });
  session = '/' + sessionId;
  const port = (vite.httpServer!.address() as { port: number }).port;
  await request('POST', session + '/url', { url: `http://127.0.0.1:${port}/tests/fixtures/app-frame.html` });
  const run = (script: string, ...args: unknown[]) => request('POST', session + '/execute/sync', { script, args });
  const deadline = Date.now() + 15_000;
  while (!await run("return !!(document.querySelector('#msg:enabled') && window.__frame?.store.attention)")) {
    assert.ok(Date.now() < deadline, 'No se abrió el chat');
    await new Promise((resolve) => setTimeout(resolve, 50));
  }

  // Conservamos el mismo editor y precargamos las fuentes locales fuera de la medida.
  const initialNight = await run(`
    return (async () => {
      const { omarchyTheme } = await import('/src/lib/omarchyTheme.ts');
      const { updateOmarchyTheme, setSkin } = await import('/src/lib/skin.ts');
      for (const font of ['Inter Variable', 'Space Grotesk Variable', 'Nunito']) {
        if (!(await document.fonts.load('600 16px "' + font + '"')).length) throw Error(font);
      }
      const { store } = window.__frame;
      const channelId = store.channel.id;
      const editor = document.querySelector('#msg');
      const message = 'Mensaje de prueba';
      editor.value = message;
      editor.dispatchEvent(new Event('input', { bubbles: true }));
      const read = () => {
        if (!editor.isConnected || !editor.checkVisibility() || editor.value !== message) {
          throw Error('Se perdió el editor o el texto visible');
        }
        if (store.channel?.id !== channelId || store.draftOf(channelId)?.text !== message) {
          throw Error('Cambió el canal o se perdió su borrador');
        }
        const style = getComputedStyle(editor);
        return [getComputedStyle(editor.closest('main')).backgroundColor, style.color,
          style.fontFamily.split(',')[0].replaceAll('"', ''), style.colorScheme];
      };
      window.changeTheme = async (value, select) => {
        const start = performance.now();
        updateOmarchyTheme(omarchyTheme(value));
        if (select) setSkin('omarchy');
        const applied = performance.now();
        await document.fonts.ready;
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        const styles = read();
        return { styles, saved: localStorage.getItem('omabot.skin'),
          apply: applied - start, total: performance.now() - start };
      };
      return read();
    })();
  `);
  const dark = { colors: { background: '#080808', foreground: '#ffffff', accent: '#ffff88' }, font: 'Inter Variable' };
  const light = { colors: { background: '#fafafa', foreground: '#000000', accent: '#001144' }, font: 'Space Grotesk Variable' };
  const darkStyles = ['rgb(8, 8, 8)', 'rgb(255, 255, 255)', dark.font, 'dark'];
  for (const [step, theme, expected] of [
    ['oscuro', dark, darkStyles],
    ['claro', light, ['rgb(250, 250, 250)', 'rgb(0, 0, 0)', light.font, 'light']],
    // La retirada vuelve hoy a Noche. El seguimiento de prefers-color-scheme sigue pendiente en #89.
    ['retirada', null, initialNight],
    ['recuperado', dark, darkStyles],
  ] as const) {
    const result = await run('return window.changeTheme(...arguments)', theme, step === 'oscuro');
    assert.deepEqual(result.styles, expected, step);
    assert.equal(result.saved, 'omarchy');
    t.diagnostic(`${step} simulado, aplicación ${result.apply.toFixed(1)} ms, hasta dos fotogramas ${result.total.toFixed(1)} ms (< 1 s = ${result.total < 1000})`);
    const dir = process.env.OMABOT_OMARCHY_CAPTURES;
    if (dir && (step === 'oscuro' || step === 'claro')) {
      await mkdir(dir, { recursive: true });
      const png = await request('GET', session + '/screenshot');
      await writeFile(join(dir, `chat-${step}.png`), Buffer.from(png, 'base64'));
    }
  }
});
