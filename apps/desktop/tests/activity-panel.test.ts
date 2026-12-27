// Actividad en Tareas con la app real y el puente ficticio. Cada petición tiene su
// propia respuesta para poder soltar las lecturas fuera de orden.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer as createSocket } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { createServer } from './vite-server.ts';

test('Actividad del primer encargo a 480 y 1280 px', { timeout: 120_000 }, async (t) => {
  if (['chromium', 'chromedriver'].some(bin => spawnSync(bin, ['--version']).status !== 0)) {
    return t.skip('Se necesitan Chromium y ChromeDriver');
  }
  const cacheDir = await mkdtemp(join(tmpdir(), 'omabot-activity-'));
  const vite = await createServer({
    cacheDir, server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  t.after(async () => {
    await vite.close();
    await rm(cacheDir, { recursive: true, force: true });
  });
  try {
    await vite.listen();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'EPERM') return t.skip('Puerto local bloqueado');
    throw error;
  }
  const socket = createSocket();
  await new Promise<void>((resolve, reject) => socket.once('error', reject).listen(0, '127.0.0.1', resolve));
  const { port } = socket.address() as { port: number };
  await new Promise<void>(resolve => socket.close(() => resolve()));
  const driver = spawn('chromedriver', [`--port=${port}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
  const wd = async (route: string, body?: unknown, method = body ? 'POST' : 'GET') => {
    const response = await fetch(`http://127.0.0.1:${port}${route}`, {
      method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
    });
    const { value } = await response.json() as { value: any };
    if (!response.ok) throw new Error(value.message);
    return value;
  };
  let session = '';
  t.after(async () => {
    try { if (session) await wd(session, undefined, 'DELETE'); } finally { driver.kill(); }
  });
  async function until(probe: () => Promise<unknown>, label: string) {
    const end = Date.now() + 15_000;
    while (Date.now() < end) {
      if (await probe()) return;
      await delay(50);
    }
    assert.fail(`No llegó a verse ${label}`);
  }
  await until(() => wd('/status').then(s => s.ready, () => false), 'ChromeDriver');
  const created = await wd('/session', { capabilities: { alwaysMatch: {
    browserName: 'chrome', 'goog:chromeOptions': {
      prefs: { 'intl.accept_languages': 'es-ES,es' },
      args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage'],
    },
  } } });
  session = `/session/${created.sessionId}`;
  const run = (script: string) => wd(session + '/execute/sync', { script, args: [] });
  const wait = (condition: string) => until(() => run('return ' + condition), condition);
  const settle = () => wd(session + '/execute/async', {
    script: 'const done = arguments[0]; requestAnimationFrame(() => requestAnimationFrame(() => done(true)))', args: [],
  });
  const url = vite.resolvedUrls!.local[0] + 'e2e/first-hour-gallery.html?screen=tasks&state=en-vivo';
  const captures = process.env.OMABOT_ACTIVITY_CAPTURES ?? '../../target/desktop-e2e-artifacts';
  await mkdir(captures, { recursive: true });
  for (const width of [480, 1280]) {
    await wd(session + '/goog/cdp/execute', {
      cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 800, deviceScaleFactor: 1, mobile: false },
    });
    await wd(session + '/url', { url });
    await wait('window.__gallery?.listTasksCalls && !!document.querySelector(".tasks .activity") && !!document.querySelector(".board-wrap > header button:enabled")');
    assert.deepEqual(await run('return [innerWidth, innerHeight]'), [width, 800]);
    await run(`
      __gallery.clearSelection();
      __gallery.addFirstTask();
      document.querySelector('.board-wrap > header button').click();
      window.reads = [];
      const invoke = __TAURI_INTERNALS__.invoke;
      __TAURI_INTERNALS__.invoke = (cmd, args, opts) => {
        const req = args?.req;
        if (req?.type === 'list_dispatches' && req.task_id === 'tarea-primer-encargo') {
          return Promise.resolve({ dispatches: [attempt] });
        }
        if (cmd !== 'request' || !['task_timeline', 'bot_timeline'].includes(req?.type)) return invoke(cmd, args, opts);
        return new Promise((resolve, reject) => reads.push({
          id: req.bot_id ?? req.task_id, send: (...entries) => resolve({ entries }), fail: () => reject('Fallo ficticio')
        }));
      };
      window.panel = () => document.querySelector('.tasks aside .panel');
      window.pick = name => document.querySelector('.team [title="Actividad de ' + name + '"]').click();
      window.task = () => document.querySelector('#task-title-tarea-primer-encargo').click();
      const base = { bot_id: 'bot-ficticio', task_id: 'tarea-primer-encargo', ts_ms: Date.now() };
      window.startEntry = { ...base, id: 1, kind: 'dispatch', dispatch_id: 'intento', attempt: 1, state: 'running' };
      window.attempt = { ...startEntry, kind: 'work', id: 'intento', started_at_ms: base.ts_ms };
      window.note = { ...base, id: 2, kind: 'note', text: 'Preparando el resumen' };
      window.finish = { ...startEntry, id: 3, state: 'done', summary: 'Resumen entregado' };
      window.liveEntry = entry => invoke('plugin:event|emit', { event: 'omabot:event', payload: { type: 'timeline_entry', entry } });
    `);
    const check = async (name: string, selector: string, expected: RegExp) => {
      await settle();
      const state = await run(`
        const el = panel().querySelector('${selector}');
        el?.scrollIntoView({ block: 'nearest' });
        const box = el?.getBoundingClientRect();
        return { text: panel().innerText, visible: !!box && box.width > 0 && box.height > 0
          && el.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)) };
      `);
      assert.match(state.text, expected, `${width} · ${name} · ${state.text}`);
      assert.ok(state.visible, `${width} · ${name} debe quedar al alcance`);
      await writeFile(join(captures, `actividad-${name}-${width}.png`), Buffer.from(await wd(session + '/screenshot'), 'base64'));
    };
    await wait('document.querySelector("#task-title-tarea-primer-encargo")');
    await run('task()');
    await wait('reads[0]?.id === "tarea-primer-encargo"');
    await check('cargando', '.empty', /Cargando actividad/);
    assert.doesNotMatch(await run('return panel().innerText'), /Sin actividad/);
    await run('reads[0].fail()');
    await check('error', '.retry', /No se pudo leer la actividad[\s\S]*Reintentar/);
    await run('panel().querySelector(".retry").click()');
    await wait('reads[1]?.id === "tarea-primer-encargo"');
    await run('reads[1].send()');
    await check('vacio', '.empty', /Sin actividad todavía/);

    await run('pick("Coordi")');
    await wait('reads[2]?.id === "bot-ficticio"');
    await run('reads[2].send(note)');
    await check('coordi', '.note .text', /Preparando el resumen/);
    await run('pick("Forja")');
    await wait('reads[3]?.id === "bot-forja"');
    await check('forja', '.empty', /Cargando actividad/);
    assert.doesNotMatch(await run('return panel().innerText'), /Preparando el resumen/);
    await run('pick("Coordi")');
    await wait('reads[4]?.id === "bot-ficticio"');
    await run('reads[3].send({...note, bot_id:"bot-forja", text:"De Forja"}); liveEntry({...note, bot_id:"bot-forja"})');
    await settle();
    assert.equal(await run('return panel().querySelectorAll(".row").length'), 0);
    await run('task()');
    await wait('reads[5]?.id === "tarea-primer-encargo"');
    await run('reads[4].fail(); reads[5].send(startEntry, note)');
    await check('en-curso', '.note .text', /Coordi · en curso[\s\S]*Preparando el resumen/);
    await run('return __gallery.disconnect()');
    await check('sin-conexion', '.empty', /Sin conexión/);
    await run('Object.assign(attempt, {state:"done", summary:finish.summary, ended_at_ms:Date.now()}); return __gallery.reconnect()');
    await wait('reads[6]?.id === "tarea-primer-encargo"');
    const notes = () => run('return [...panel().querySelectorAll(".note .text")].map(el => el.innerText)');
    assert.deepEqual(await notes(), [], `${width} px: no queda la nota anterior al corte`);
    await run('liveEntry(note); liveEntry(note)');
    await settle();
    assert.deepEqual(await notes(), ['Preparando el resumen'],
      `${width} px: la nota en vivo aparece una sola vez antes de recibir la página`);
    await run('reads[6].send(startEntry, note, finish)');
    await check('entregado', '.dispatch:not(.note) .text', /Coordi · terminado[\s\S]*Resumen entregado/);
    await run('liveEntry(finish)');
    await settle();
    const rows = await run('return [...panel().querySelectorAll(".row")].map(el => el.innerText)');
    assert.equal(rows.length, 3);
    assert.match(rows[0], /Coordi · en curso/);
    assert.match(rows[1], /Preparando el resumen/);
    assert.match(rows[2], /Coordi · terminado[\s\S]*Resumen entregado/);
    assert.equal(await run('return reads.length'), 7);
  }
});
