// Buzón ficticio (#909): navegación por teclado, cita, prioridad, borrador local y 480 px.
// Requiere Chromium y ChromeDriver; no se ejecuta en el flujo de la issue hasta liberar el turno.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';

test('bandeja de trabajo: teclado, borrador recuperable y diseño a 480 px', { timeout: 120_000 }, async (t) => {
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
    for (const width of [1280, 480]) {
      await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 900, deviceScaleFactor: 1, mobile: false } });
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/work-inbox.html?width=${width}` });
      await until(`return document.querySelectorAll('.task').length === 1`);
      assert.equal(await execute('return document.querySelectorAll(".thread").length'), 1);
      await execute('document.querySelector("summary").click()');
      assert.equal(await execute('return document.querySelector("#work-draft").value'), width === 1280 ? 'Texto anterior' : 'Borrador por teclado');
      await execute(`document.querySelector('.thread').focus()`);
      await key('\uE007');
      assert.equal(await execute<string>('return document.activeElement.classList.contains("thread") ? document.activeElement.textContent.includes("Borrador conservado") : false'), true,
        'Enter abre el hilo enfocado');
      await execute(`document.querySelector('#work-draft').value='Borrador por teclado'; document.querySelector('#work-draft').dispatchEvent(new Event('input',{bubbles:true}))`);
      await until(`return JSON.parse(localStorage.getItem('omabot.work-inbox.v1')||'{}').threads?.some(t=>t.draft?.text==='Borrador por teclado')`);
      assert.equal(await execute<boolean>('return document.querySelector(".quote-link") === null && !document.body.textContent.includes("Reunión del viernes")'), true);
      assert.equal(await execute<boolean>('return document.documentElement.scrollWidth <= window.innerWidth'), true, 'sin desbordamiento horizontal');
      await execute('document.querySelector("summary").click()');
      if (captures) {
        const png = await command('GET', '/screenshot');
        await mkdir(captures, { recursive: true });
        await writeFile(path.join(captures, `bandeja-trabajo-${width}.png`), Buffer.from(png, 'base64'));
      }
      await execute('Array.from(document.querySelectorAll("header button")).find(b => b.textContent.trim() === "Actualizar").click()');
      await until('return document.querySelector("[role=alert]") && document.querySelector(".task")');
      await execute('Array.from(document.querySelectorAll("header button")).find(b => b.textContent.trim() === "Actualizar").click()');
      await until('return document.body.textContent.includes("No hay tareas en Logseq") && !document.querySelector(".task")');
      assert.equal(await execute('return document.querySelector("#work-draft").value'), 'Borrador por teclado');
    }
    for (const width of [1280, 480]) {
      await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 900, deviceScaleFactor: 1, mobile: false } });
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/work-inbox.html?muestra&width=${width}` });
      await until(`return document.querySelectorAll('.task').length === 4`);
      assert.deepEqual(await execute(`return [...document.querySelectorAll('[aria-label="Estado de las tareas"] button')].map((b) => b.textContent.trim())`),
        ['Pendiente 4', 'En espera 1', 'Resuelto 0'], 'una tarea cerrada sin fecha no se da por reciente');
      assert.deepEqual(await execute(`return [...document.querySelectorAll('.task-group')].map((h) => h.textContent)`), ['Tienda', 'Casa'], 'primero lo más prioritario');
      const text = await execute<string>('return document.querySelector("main").innerText');
      assert.match(text, /última nota diaria de esta carpeta es del 10 de enero de 2026/);
      assert.match(text, /En curso · Prioridad media/);
      assert.doesNotMatch(text, /\[#|\[\[|#esperando/, 'sin marcas internas de Logseq');
      assert.equal(await execute<boolean>('return document.documentElement.scrollWidth <= window.innerWidth'), true);
      if (captures) await writeFile(path.join(captures, `bandeja-logseq-${width}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
    }
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/work-inbox.html` });
    await until(`return document.querySelectorAll('.task').length === 1`);
    await execute('Array.from(document.querySelectorAll("header button")).find(b => b.textContent.includes("carpeta")).click()');
    await until('return window.selectionReady()');
    await execute('void window.remountInbox()');
    await until('return document.body.textContent.includes("Consultando Logseq")');
    await execute('window.resolveSelection()');
    await until('return document.body.textContent.includes("Tarea del grafo elegido")');
    assert.equal(await execute<boolean>('return !document.body.textContent.includes("Revisar el calendario")'), true);
    await execute('Array.from(document.querySelectorAll("header button")).find(b => b.textContent.includes("carpeta")).click()');
    await until('return window.selectionReady()');
    await execute('void window.remountInbox()');
    await until('return document.body.textContent.includes("Consultando Logseq")');
    await execute('window.rejectSelection()');
    await until('return document.body.textContent.includes("Selección fallida") && document.body.textContent.includes("Tarea del grafo elegido")');
  } finally {
    if (session) await closeSession?.().catch(() => undefined);
    driver?.kill();
    await vite.close();
  }
});
