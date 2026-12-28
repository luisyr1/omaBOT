// Informes cruzados al reabrir Tareas: dos encargos de bots distintos (Faro y Nube) terminan en el
// mismo milisegundo; se abren ambos resultados, se sale de Tareas y se vuelve con la lista invertida
// (Recargar y reapertura de la página). Por ID, cada tarjeta y su detalle conservan título, bot,
// estado e informe, una sola vez. A 480 y 1280 px, con éxito+fallo y éxito+éxito, y con un control
// negativo (`cruce=1`, el doble intercambia los informes) que la prueba tiene que detectar.
// Con OMABOT_TWO_REPORTS_CAPTURES=<carpeta> guarda capturas de cada paso y `registro.json`.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const IDS = ['tarea-faro-a1', 'tarea-nube-b2'] as const;
type Caso = 'exito-fallo' | 'exito-exito' | 'control-cruce';
type Expected = Record<string, { title: string; bot: string; outcome: 'done' | 'failed'; report: string }>;
type DetailCheck = { title: boolean; sub: boolean; meta: boolean; report: boolean; noOther: boolean };
type Observed = { when: string; id: string; reports: string[]; ok: DetailCheck };
type RunResult = { failures: string[]; details: Observed[]; expected: Expected };

test('Tareas: dos encargos terminados a la vez conservan cada uno su informe al volver con la lista inversa', { timeout: 300_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_TWO_REPORTS_CAPTURES;
  const log: Record<string, unknown>[] = [];
  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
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
        method,
        headers: { 'content-type': 'application/json' },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await waitUntil(async () => {
      try { return (await wd('GET', '/status')).ready; } catch { return false; }
    }, driver);

    const galleryUrl = (caso: string, fase: string, cruce = false) =>
      `http://127.0.0.1:${appPort}/e2e/first-hour-gallery.html?screen=tasks&state=dos-encargos&caso=${caso}&fase=${fase}${cruce ? '&cruce=1' : ''}`;

    /** Un recorrido en una sesión nueva (almacenamiento limpio); devuelve los fallos observados. */
    const run = async (width: number, height: number, caso: Caso): Promise<RunResult> => {
      const failures: string[] = [];
      const details: Observed[] = [];
      const created = await wd('POST', '/session', {
        capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
          prefs: { 'intl.accept_languages': 'es-ES,es' },
          args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars', `--window-size=${width},${height}`],
        } } },
      });
      session = created.sessionId;
      const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
      const execute = (script: string, args: unknown[] = []) => command('POST', '/execute/sync', { script, args });
      const executeAsync = (script: string) => command('POST', '/execute/async', { script, args: [] });
      await command('POST', '/goog/cdp/execute', {
        cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height, deviceScaleFactor: 1, mobile: false },
      });
      const settle = () => executeAsync('const done = arguments[arguments.length - 1]; requestAnimationFrame(() => requestAnimationFrame(() => done(true)));');
      const tag = `${caso}-${width}`;
      let shots = 0;
      const capture = async (name: string) => {
        if (!captures) return null;
        await settle();
        await mkdir(captures, { recursive: true });
        shots += 1;
        const file = `${tag}-${String(shots).padStart(2, '0')}-${name}.png`;
        await writeFile(path.join(captures, file), Buffer.from(await command('GET', '/screenshot'), 'base64'));
        return file;
      };
      const step = (name: string, data: Record<string, unknown> = {}) => log.push({ caso, width, step: name, ...data });
      const check = (ok: boolean, what: string, observed: unknown) => {
        if (!ok) failures.push(`${tag}: ${what} · observado ${JSON.stringify(observed)}`);
      };
      const api = (expression: string) => execute(`return window.__gallery.twoReports.${expression}`);
      /** Pulsa por WebDriver el elemento visible cuyo texto o nombre accesible empieza por `label`. */
      const click = async (selector: string, label: string) => {
        const id = await waitUntil(async () => {
          const found = await execute(`
            const [selector, label] = arguments;
            const visible = (el) => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0
              && r.right > 0 && r.left < innerWidth && !el.closest('[inert]'); };
            return [...document.querySelectorAll(selector)].find((el) => visible(el) && !el.disabled
              && ((el.getAttribute('aria-label') ?? '').startsWith(label) || el.textContent.trim().startsWith(label))) ?? null;`,
          [selector, label]);
          return found ? found[ELEMENT] : null;
        }, driver, () => execute(`return document.querySelector('main')?.innerText.slice(0, 400)`));
        await command('POST', `/element/${id}/click`, {});
        await settle();
      };
      const rail = async (label: string) => {
        if (width < 720) await click('button.nav-toggle', 'Menú');
        await click('.rail-item', label);
      };
      const open = async (fase: string, cruce = false) => {
        await command('POST', '/url', { url: galleryUrl(caso === 'control-cruce' ? 'exito-fallo' : caso, fase, cruce) });
        await waitUntil(() => execute(`return document.documentElement.dataset.galleryReady === 'true'
          && document.querySelectorAll('.board article.card').length + document.querySelectorAll('details.col').length > 0 || null`), driver);
      };

      /** Tarjeta por ID: copias, título, bot, estado y columna; y el orden de todas. */
      const board = () => execute(`
        const ids = arguments[0];
        const cards = {};
        for (const id of ids) {
          const titles = document.querySelectorAll('#task-title-' + CSS.escape(id));
          const article = titles[0]?.closest('article');
          const col = article?.closest('.col');
          cards[id] = article ? {
            copies: titles.length,
            title: titles[0].textContent.trim(),
            who: article.querySelector('.who')?.textContent.trim() ?? null,
            label: article.querySelector('.state')?.textContent.trim(),
            column: col?.tagName === 'DETAILS' ? col.querySelector('summary')?.id.replace('-summary', '') : col?.querySelector(':scope > h2')?.id ?? null,
          } : { copies: titles.length };
        }
        return { cards, order: [...document.querySelectorAll('.board article.card .title')].map((b) => b.id.replace('task-title-', '')),
          total: document.querySelectorAll('.board article.card').length };`, [IDS]);
      /** Panel de detalle de la tarea abierta. */
      const detail = () => execute(`
        const aside = document.querySelector('.tasks aside');
        const result = aside?.querySelector('.result');
        return {
          title: aside?.querySelector('.atitle')?.textContent.trim() ?? null,
          sub: aside?.querySelector('.asub')?.textContent.replace(/\\s+/g, ' ').trim() ?? null,
          meta: result?.querySelector('.rmeta')?.textContent.replace(/\\s+/g, ' ').trim() ?? null,
          reports: [...(result?.querySelectorAll('.rtext') ?? [])].map((p) => p.textContent.trim()),
          asideText: aside?.innerText ?? '',
        };`);

      await open(caso === 'control-cruce' ? 'reabierta' : 'inicial', caso === 'control-cruce');
      const expected = await api('expected') as Expected;
      const label = (id: string, opened: boolean) => expected[id].outcome === 'failed'
        ? 'fallida' : opened ? 'informe visto' : 'informe por revisar';
      const column = (id: string) => (expected[id].outcome === 'failed' ? 'tasks-other' : 'tasks-done');

      /** «Terminadas» empieza plegada: se despliega como la persona, con un clic en su resumen. */
      const unfoldClosed = async () => {
        for (const id of ['tasks-done-summary', 'tasks-other-summary']) {
          if (await execute(`return document.getElementById(arguments[0])?.parentElement.open === false`, [id])) {
            await execute(`document.getElementById(arguments[0]).click()`, [id]);
          }
        }
      };
      const verifyBoard = async (when: string, opened: Record<string, boolean>) => {
        await unfoldClosed();
        const seen = await board();
        step(`tablero ${when}`, seen);
        check(seen.total === 2, `${when}: dos tarjetas en el tablero`, seen.total);
        for (const id of IDS) {
          const want = { copies: 1, title: expected[id].title, who: expected[id].bot, label: label(id, opened[id]), column: column(id) };
          let same = true;
          try { assert.deepStrictEqual(seen.cards[id], want); } catch { same = false; }
          check(same, `${when}: tarjeta ${id}`, { esperado: want, visto: seen.cards[id] });
        }
        return seen;
      };
      /** Abre la tarjeta por ID con un clic real y comprueba su detalle. */
      const openAndVerify = async (id: string, when: string) => {
        await unfoldClosed();
        await click(`#task-title-${id}`, expected[id].title);
        const other = IDS.find((x) => x !== id)!;
        const d = await waitUntil(async () => {
          const value = await detail();
          return value.title === expected[id].title && value.reports.length ? value : null;
        }, driver, detail);
        const state = { done: 'Terminado', failed: 'Fallido' }[expected[id].outcome];
        const ok: DetailCheck = {
          title: d.title === expected[id].title,
          sub: d.sub === `${label(id, true)} · ${expected[id].bot}`,
          meta: d.meta === `${expected[id].bot} · ${state} · ${d.meta?.split(' · ').at(-1)}` && /01:06$/.test(d.meta ?? ''),
          report: d.reports.length === 1 && d.reports[0] === expected[id].report,
          noOther: !d.asideText.includes(expected[other].report.split(':')[0] + ':') && !d.asideText.includes(expected[other].title),
        };
        step(`detalle ${id} ${when}`, { detalle: { title: d.title, sub: d.sub, meta: d.meta, reports: d.reports }, ok });
        details.push({ when, id, reports: d.reports, ok });
        check(Object.values(ok).every(Boolean), `${when}: detalle de ${id}`, { ok, detalle: { ...d, asideText: undefined } });
      };

      const NORMAL = [...IDS];
      const REVERSED = [...IDS].reverse();
      /** Cada lectura de `list_tasks` desde `from` devolvió exactamente `want` (y hubo al menos una). */
      const verifyReads = async (when: string, from: number, want: string[]) => {
        const reads = ((await api('calls')).list_tasks_orders as string[][]).slice(from);
        step(`lecturas ${when}`, { reads });
        check(reads.length > 0 && reads.every((r) => JSON.stringify(r) === JSON.stringify(want)),
          `${when}: list_tasks devuelve ${want.join(',')}`, reads);
      };
      /** En éxito+éxito las dos tarjetas comparten columna: el orden visual sigue al de la lista. */
      const verifyVisualOrder = (when: string, seen: { order: string[] }, want: string[]) =>
        check(JSON.stringify(seen.order) === JSON.stringify(want), `${when}: orden visual ${want.join(',')}`, seen.order);

      try {
        if (caso === 'control-cruce') {
          // Solo la reapertura con el doble que cruza los informes: la prueba tiene que detectarlo.
          await verifyBoard('control reabierta', { 'tarea-faro-a1': false, 'tarea-nube-b2': true });
          await verifyReads('control reabierta', 0, REVERSED);
          for (const id of IDS) await openAndVerify(id, 'control reabierta');
          step('control negativo', { fallos: failures, captura: await capture('control-cruce-detalle') });
          return { failures, details, expected };
        }

        // 1. Ambos encargos en curso.
        await waitUntil(async () => {
          const b = await board();
          return b.total === 2 && IDS.every((id) => b.cards[id]?.label === 'en curso') ? b : null;
        }, driver, board);
        await verifyReads('inicio', 0, NORMAL);
        verifyVisualOrder('inicio', await board(), NORMAL);
        step('inicio', { calls: await api('calls'), captura: await capture('en-curso') });

        // 2. Terminan en el mismo milisegundo.
        const ended = await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.twoReports.finishBoth().then(done, (e) => done(String(e)));');
        step('terminan a la vez', { ended });
        check(Array.isArray(ended) && ended.length === 2
          && new Set(ended.map((e: { ended_at_ms: number }) => e.ended_at_ms)).size === 1, 'mismo instante de fin', ended);
        await waitUntil(async () => {
          await unfoldClosed();
          const b = await board();
          return IDS.every((id) => b.cards[id]?.label === label(id, false)) ? b : null;
        }, driver, board);
        await verifyBoard('al terminar', { 'tarea-faro-a1': false, 'tarea-nube-b2': false });
        step('al terminar', { captura: await capture('terminados') });

        // 3. Abre los dos resultados.
        for (const id of IDS) {
          await openAndVerify(id, 'primera apertura');
          step(`abierto ${id}`, { captura: await capture(`detalle-${id}`) });
        }
        const opened = { 'tarea-faro-a1': true, 'tarea-nube-b2': true };
        await verifyBoard('tras abrir ambos', opened);

        // 4. Sale de Tareas, el doble invierte la lista, vuelve y recarga.
        await rail('Conversaciones');
        await waitUntil(async () => ((await api('view()')).kind === 'chat' ? true : null), driver);
        step('fuera de Tareas', { captura: await capture('conversaciones') });
        await api('reverse()');
        const callsBefore = (await api('calls')).list_tasks;
        await rail('Tareas');
        await waitUntil(async () => ((await api('view()')).kind === 'tasks' ? true : null), driver);
        step('vuelta sin recargar', { board: await board(), captura: await capture('vuelta') });
        await click('.board-wrap > header button', 'Recargar');
        await waitUntil(async () => {
          const calls = await api('calls');
          const loading = await execute(`return [...document.querySelectorAll('.board-wrap > header button')].some((b) => b.textContent.includes('Actualizando'))`);
          return calls.list_tasks > callsBefore && !loading ? calls : null;
        }, driver);
        const afterReload = await verifyBoard('tras Recargar con lista inversa', opened);
        await verifyReads('tras Recargar', callsBefore, REVERSED);
        if (caso === 'exito-exito') verifyVisualOrder('tras Recargar', afterReload, REVERSED);
        step('Recargar', { order: afterReload.order, captura: await capture('recargada-inversa') });
        for (const id of [...IDS].reverse()) {
          await openAndVerify(id, 'tras Recargar');
          step(`reabierto ${id}`, { captura: await capture(`recargada-detalle-${id}`) });
        }

        // 5. Reapertura completa de la página con la lista inversa (el estado vive en el doble).
        await open('reabierta');
        const reopened = await verifyBoard('reapertura de la página', opened);
        await verifyReads('reapertura', 0, REVERSED);
        if (caso === 'exito-exito') verifyVisualOrder('reapertura', reopened, REVERSED);
        step('reapertura', { order: reopened.order, captura: await capture('reabierta') });
        for (const id of [...IDS].reverse()) {
          await openAndVerify(id, 'reapertura');
          step(`reapertura ${id}`, { captura: await capture(`reabierta-detalle-${id}`) });
        }
        step('lecturas', { calls: await api('calls') });
        return { failures, details, expected };
      } finally {
        await wd('DELETE', `/session/${session}`).catch(() => {});
        session = undefined;
      }
    };

    for (const [width, height] of [[480, 800], [1280, 800]]) {
      for (const caso of ['exito-fallo', 'exito-exito'] as const) {
        await t.test(`${caso} a ${width} px`, async () => {
          const { failures } = await run(width, height, caso);
          assert.deepEqual(failures, [], `${caso} a ${width} px: cada tarjeta y su detalle conservan su informe`);
        });
      }
      await t.test(`control negativo a ${width} px`, async () => {
        const { failures, details, expected } = await run(width, height, 'control-cruce');
        // Exactamente un fallo por detalle (ninguno de tablero ni de lecturas)…
        assert.equal(failures.length, IDS.length, `${width} px: solo fallan los dos detalles (${JSON.stringify(failures)})`);
        for (const id of IDS) {
          const other = IDS.find((x) => x !== id)!;
          const seen = details.filter((d) => d.id === id);
          assert.equal(seen.length, 1, `${width} px: un detalle observado de ${id}`);
          // …y cada panel muestra un único texto, que es justo el informe del otro ID, con título,
          // bot y estado propios intactos.
          assert.deepEqual(seen[0].reports, [expected[other].report], `${width} px: ${id} muestra el informe de ${other}`);
          assert.deepEqual(seen[0].ok, { title: true, sub: true, meta: true, report: false, noOther: false },
            `${width} px: en ${id} solo cambia el informe`);
          assert.equal(failures.filter((f) => f.includes(`detalle de ${id}`)).length, 1, `${width} px: un fallo de ${id}`);
        }
      });
    }
  } finally {
    if (captures) {
      await mkdir(captures, { recursive: true });
      await writeFile(path.join(captures, 'registro.json'), JSON.stringify(log, null, 2));
    }
    if (session && driver?.exitCode === null) {
      const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7);
      if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' }).catch(() => {});
    }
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
  const address = server.address() as { port: number };
  await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  return address.port;
}

async function waitUntil<T>(
  probe: () => Promise<T | false | null>,
  process?: ReturnType<typeof spawn>,
  diagnose?: () => Promise<unknown>,
): Promise<T> {
  const deadline = Date.now() + 15_000;
  let lastError: unknown;
  while (Date.now() < deadline) {
    if (process?.exitCode !== null && process?.exitCode !== undefined) throw new Error(`ChromeDriver terminó (${process.exitCode})`);
    try {
      const value = await probe();
      if (value !== false && value !== null && value !== undefined) return value as T;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  const detail = diagnose ? await diagnose().then((d) => JSON.stringify(d), () => 'sin diagnóstico') : '';
  throw new Error(`Se agotó la espera${lastError ? `: ${lastError}` : ''}${detail ? ` · ${detail}` : ''}`);
}
