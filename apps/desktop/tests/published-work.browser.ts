// Bandeja que publica un bot (#1777): 63 tareas, estados, búsqueda, teclado y temas a 480 y 1280 px.
// Requiere Chromium y ChromeDriver; no se ejecuta en el flujo de la issue hasta liberar el turno.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';

test('la bandeja de un bot: 63 tareas, estados, búsqueda y temas', { timeout: 120_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_WORK_INBOX_CAPTURES;
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  let closeSession: (() => Promise<void>) | undefined;
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') { t.skip('El entorno bloquea el puerto local de la prueba'); return; }
      throw error;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    const driverPort = 9515 + Math.floor(Math.random() * 1000);
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    const deadline = Date.now() + 10_000;
    while (!(await wd('GET', '/status').catch(() => undefined))?.ready) {
      if (Date.now() > deadline) throw new Error('ChromeDriver no inició');
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    const created = await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage'] } } } });
    session = created.sessionId;
    closeSession = () => wd('DELETE', `/session/${session}`).then(() => undefined);
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const execute = <T>(script: string): Promise<T> => command('POST', '/execute/sync', { script, args: [] });
    const key = (value: string) => command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }] });
    const until = async (script: string) => {
      for (let i = 0; i < 100; i += 1) {
        const found = await execute<boolean>(script);
        if (found) return;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      throw new Error('La vista de bandeja no terminó de cargar');
    };
    for (const [skin, width] of [['noche', 1280], ['negro', 1280], ['blanco', 480]] as const) {
      await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 900, deviceScaleFactor: 1, mobile: false } });
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/published-work.html?skin=${skin}` });
      await until(`return document.querySelectorAll('.task').length === 61`);
      assert.deepEqual(await execute(`return [...document.querySelectorAll('.states button')].map((b) => b.textContent.trim())`), ['Pendiente 61', 'En curso 1', 'En espera 1', 'Resuelto 0']);
      assert.equal(await execute(`return document.querySelector('.task .title').textContent`), 'Confirmar los precios de primavera', 'lo prioritario, lo primero');
      assert.equal(await execute('return document.documentElement.scrollWidth <= window.innerWidth'), true, `sin desborde (${skin}, ${width})`);
      if (captures) { await mkdir(captures, { recursive: true }); await writeFile(path.join(captures, `bandeja-bot-${skin}-${width}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64')); }
      await execute(`document.querySelector('.states button:nth-child(3)').focus()`);
      await key('\uE007');
      await until(`return document.querySelectorAll('.task').length === 1`);
      assert.match(await execute<string>(`return document.querySelector('.task').textContent`), /Presupuesto del escaparate/);
      await execute(`const box = document.querySelector('.search input'); box.value = 'nada'; box.dispatchEvent(new Event('input', { bubbles: true }))`);
      await until(`return document.querySelector('.empty')?.textContent.includes('Nada coincide')`);
    }
    // En la app de verdad: se llega a la última tarea y la pestaña de un bot borrado desaparece.
    for (const width of [1280, 480]) {
      await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 800, deviceScaleFactor: 1, mobile: false } });
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/app-frame.html?bandeja` });
      await until('return !!window.__frame?.store.connected');
      await execute(`window.__frame.store.view = { kind: 'work-inbox' }`);
      await until(`return document.querySelectorAll('.task').length === 63`);
      assert.deepEqual(await execute(`return [...document.querySelectorAll('.origins button')].map((b) => b.textContent)`), ['De Coordi', 'De Redactor', 'De una carpeta']);
      await execute(`[...document.querySelectorAll('.task')].at(-1).scrollIntoView({ block: 'end' })`);
      assert.equal(await execute(`const box = [...document.querySelectorAll('.task')].at(-1).getBoundingClientRect(); return document.elementFromPoint(box.left + 20, box.bottom - 6)?.closest('.task')?.textContent.includes('Tarea 63 de coordi') ?? false`), true, `la última tarea se ve a ${width}`);
      await execute(`document.querySelector('.origins').scrollIntoView(); document.querySelectorAll('.origins button')[1].focus()`);
      await key('\uE007');
      await until(`return document.querySelectorAll('.task').length === 2`);
      if (captures) await writeFile(path.join(captures, `bandeja-app-${width}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
      await execute(`void window.__frame.deleteBot('redactor')`);
      await until(`return document.querySelectorAll('.origins button').length === 2 && document.querySelectorAll('.task').length === 63`);
    }
  } finally {
    if (session) await closeSession?.().catch(() => undefined);
    driver?.kill();
    await vite.close();
  }
});
