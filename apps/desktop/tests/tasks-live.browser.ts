// Tablero de Tareas en vivo (#81): la app real con el puente Tauri simulado recibe los eventos
// `task_*` del primer encargo y mueve la tarjeta de columna sin volver a pedir la lista.
// Con OMABOT_TASKS_CAPTURES=<carpeta> guarda capturas ancha (1280) y estrecha (480) de cada paso.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

// Sin PR no se muestra la CI (`ci: null`); con PR, sí.
const STEPS = [
  { state: 'pending', column: 'tasks-todo', label: 'pendiente', who: null, ci: null },
  { state: 'in_progress', column: 'tasks-doing', label: 'en curso', who: 'Forja', ci: null },
  { state: 'pr_open', column: 'tasks-doing', label: 'PR abierto', who: 'Forja', ci: 'Comprobaciones · En verde' },
  { state: 'awaiting_merge', column: 'tasks-merge', label: 'espera tu aprobación', who: 'Forja', ci: 'Comprobaciones · En verde' },
  { state: 'merged', column: 'tasks-done', label: 'fusionada', who: 'Forja', ci: 'Comprobaciones · En verde' },
];

test('Tareas: el primer encargo avanza de columna con eventos y sigue a la vista al terminar', { timeout: 120_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_TASKS_CAPTURES;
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
    const created = await wd('POST', '/session', {
      capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
        prefs: { 'intl.accept_languages': 'es-ES,es' },
        args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars', '--window-size=1280,800'],
      } } },
    });
    session = created.sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const execute = (script: string, args: unknown[] = []) => command('POST', '/execute/sync', { script, args });
    const executeAsync = (script: string) => command('POST', '/execute/async', { script, args: [] });

    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/first-hour-gallery.html?screen=tasks&state=en-vivo` });
    await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas')
      && window.__gallery?.listTasksCalls === 1`), undefined,
    () => execute(`return { calls: window.__gallery?.listTasksCalls, main: document.querySelector('main')?.innerText.slice(0, 300) }`));
    // Si la página se recargara, esta marca desaparecería.
    await execute('window.__sinRecargar = true');

    const card = () => execute(`
      const title = document.getElementById('task-title-tarea-viva');
      const article = title?.closest('article');
      const col = article?.closest('.col');
      if (!article || !col) return null;
      return {
        column: col.querySelector(':scope > h2')?.id ?? (col.tagName === 'DETAILS' ? 'tasks-done' : null),
        label: article.querySelector('.state')?.textContent.trim(),
        who: article.querySelector('.who')?.textContent.trim() ?? null,
        ci: [...article.querySelectorAll('span')].map((s) => s.textContent.trim()).find((s) => s.startsWith('Comprobaciones ·')) ?? null,
        // Dentro del área visible del tablero (que tiene su propio desplazamiento).
        visible: (() => {
          const card = article.getBoundingClientRect();
          const board = document.querySelector('.board').getBoundingClientRect();
          return card.height > 0 && card.top < board.bottom && card.bottom > board.top
            && card.left >= board.left - 1 && card.right <= board.right + 1;
        })(),
        open: col.tagName !== 'DETAILS' || col.open,
        reload: !window.__sinRecargar,
        listTasksCalls: window.__gallery.listTasksCalls,
      };`);

    // Con el panel de la tarea abierto, el tablero cabe a lo ancho: sin desplazamiento lateral,
    // la primera columna entera y la última fila alcanzable bajando dentro del tablero.
    const fits = async (when: string) => {
      const layout = await execute(`
        const board = document.querySelector('.board');
        const cols = [...board.querySelectorAll(':scope > .col')];
        const box = board.getBoundingClientRect();
        const first = cols[0].getBoundingClientRect();
        const before = board.scrollTop;
        board.scrollTop = board.scrollHeight;
        const last = cols.at(-1).getBoundingClientRect();
        // Bajando del todo se llega al final de la última sección (puede ser más alta que el tablero).
        const lastReachable = last.bottom <= board.getBoundingClientRect().bottom + 1;
        board.scrollTop = before;
        return {
          aside: !!document.querySelector('aside .ahead'),
          horizontal: board.scrollWidth > board.clientWidth + 1 || board.scrollLeft !== 0,
          firstWhole: first.left >= box.left - 1 && first.right <= box.right + 1,
          lastReachable,
        };`);
      assert.deepEqual(layout, { aside: true, horizontal: false, firstWhole: true, lastReachable: true },
        `${when}: el tablero cabe con el panel abierto`);
    };

    const geometry = () => execute(`
      const rect = (element) => element.getBoundingClientRect();
      const inside = (inner, outer) => inner.width > 0 && inner.height > 0
        && inner.left >= outer.left - 1 && inner.top >= outer.top - 1
        && inner.right <= outer.right + 1 && inner.bottom <= outer.bottom + 1;
      const overlaps = (a, b) => a.left < b.right && a.right > b.left
        && a.top < b.bottom && a.bottom > b.top;
      const title = document.getElementById('task-title-tarea-viva');
      const card = title?.closest('article');
      const board = document.querySelector('.board');
      const aside = document.querySelector('aside');
      if (!title || !card || !board || !aside) return null;
      const col = card.closest('.col');
      const foot = card.querySelector('.foot');
      window.__taskGeometry = () => {
        const titleRect = rect(title);
        const cardRect = rect(card);
        const footRect = rect(foot);
        const currentAside = rect(aside);
        const currentBoard = rect(board);
        const currentColumn = rect(col);
        const currentViewport = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
        return {
          titleInsideBoard: inside(titleRect, currentBoard),
          cardInsideBoard: inside(cardRect, currentBoard),
          titleInsideViewport: inside(titleRect, currentViewport),
          cardInsideViewport: inside(cardRect, currentViewport),
          cardInsideColumn: inside(cardRect, currentColumn),
          footInsideBoard: inside(footRect, currentBoard),
          footInsideViewport: inside(footRect, currentViewport),
          footInsideColumn: inside(footRect, currentColumn),
          titleOverlapsAside: overlaps(titleRect, currentAside),
          cardOverlapsAside: overlaps(cardRect, currentAside),
          footOverlapsAside: overlaps(footRect, currentAside),
          measured: { inner: [innerWidth, innerHeight], board: [currentBoard.top, currentBoard.bottom], card: [cardRect.top, cardRect.bottom], aside: [currentAside.top, currentAside.bottom], rows: getComputedStyle(document.querySelector('.tasks')).gridTemplateRows },
        };
      };
      window.__taskGeometryFits = () => {
        const value = window.__taskGeometry();
        return value.titleInsideBoard && value.cardInsideBoard && value.titleInsideViewport
          && value.cardInsideViewport && value.cardInsideColumn && value.footInsideBoard
          && value.footInsideViewport && value.footInsideColumn && !value.titleOverlapsAside
          && !value.cardOverlapsAside && !value.footOverlapsAside;
      };
      return window.__taskGeometry();
      `);

    // La tarjeta viaja a su columna: se mide donde se queda, no a medio camino.
    const atRest = () => waitUntil(() => execute(`return document.querySelector('.board')
      .getAnimations({ subtree: true }).every((animation) => animation.playState !== 'running') || null`), driver);

    const assertGeometry = async (label: string) => {
      await atRest();
      const measured = await geometry();
      assert.equal(await execute('return window.__taskGeometryFits()'), true,
        `${label}: título, tarjeta y pie completos deben quedar en tablero, columna y ventana, sin invadir el panel (${JSON.stringify(measured)})`);
      // Control negativo: recorta 8 px del pie de la tarjeta y aplica el mismo predicado.
      const negative = await execute(`
        const card = document.getElementById('task-title-tarea-viva').closest('article');
        const board = document.querySelector('.board').getBoundingClientRect();
        const before = card.style.transform;
        card.style.transform = 'translateY(0px)';
        const offset = board.bottom - card.getBoundingClientRect().bottom + 8;
        card.style.transform = 'translateY(' + offset + 'px)';
        const fits = window.__taskGeometryFits();
        card.style.transform = before;
        return fits;`);
      assert.equal(negative, false, `${label}: control negativo detecta 8 px del pie fuera del tablero`);
    };
    // A 480 px el tablero no se desplaza por dentro: baja la página, y el borde inferior de la
    // tarjeta elegida queda dentro de la zona visible del tablero (`.board-wrap`).
    const narrowCard = async (when: string) => {
      await atRest();
      const result = await execute(`
        const article = document.getElementById('task-title-tarea-viva')?.closest('article');
        const board = document.querySelector('.board');
        const wrap = document.querySelector('.board-wrap');
        if (!article || !board || !wrap) return null;
        const card = article.getBoundingClientRect();
        const area = wrap.getBoundingClientRect();
        const aside = document.querySelector('aside')?.getBoundingClientRect();
        return {
          boardScrolls: board.scrollHeight > board.clientHeight + 1,
          whole: card.height > 0 && card.top >= area.top - 1 && card.bottom <= area.bottom + 1
            && card.bottom <= innerHeight,
          cardOverlapsAside: !!aside && card.bottom > aside.top + 1 && card.top < aside.bottom - 1,
        };`);
      assert.deepEqual(result, { boardScrolls: false, whole: true, cardOverlapsAside: false },
        `${when}: el tablero no se desplaza por dentro, la tarjeta elegida se ve entera y no invade el panel`);
    };
    await fits('al abrir la tarea');

    const resize = async (width: number, height: number) => {
      await command('POST', '/window/rect', { width, height });
      let nextAdjustment = Date.now();
      await waitUntil(async () => {
        const viewport = await execute('return { width: innerWidth, height: innerHeight }');
        if (Math.abs(viewport.width - width) <= 2 && Math.abs(viewport.height - height) <= 2) return viewport;
        // ChromeDriver fija el tamaño exterior y puede responder antes de que cambie el viewport.
        // Corrige sobre la medida actual, con pausa entre intentos, para no acumular ajustes con
        // una lectura todavía antigua.
        if (Date.now() >= nextAdjustment) {
          const outer = await command('GET', '/window/rect');
          await command('POST', '/window/rect', {
            width: outer.width + width - viewport.width,
            height: outer.height + height - viewport.height,
          });
          nextAdjustment = Date.now() + 250;
        }
        return false;
      }, driver, async () => ({
        viewport: await execute('return { width: innerWidth, height: innerHeight }'),
        window: await command('GET', '/window/rect'),
      }));
      await executeAsync('const done = arguments[arguments.length - 1]; requestAnimationFrame(() => requestAnimationFrame(() => done(true)));');
    };

    // Ejecuta el recorrido completo en los dos tamaños aunque no se soliciten PNG.
    for (const width of [1280, 480]) {
      await resize(width, 800);
      await command('POST', '/url', {
        url: `http://127.0.0.1:${appPort}/e2e/first-hour-gallery.html?screen=tasks&state=auditoria-carga&run=${width}`,
      });
      await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas')
        && window.__gallery?.listTasksCalls === 1`));
      const capture = async (name: string) => {
        if (!captures) return;
        await mkdir(captures, { recursive: true });
        const png = Buffer.from(await command('GET', '/screenshot'), 'base64');
        await writeFile(path.join(captures, `tareas-carga-${name}-${width}.png`), png);
      };
      const taskListText = () => execute(`return document.querySelector('.board-wrap')?.innerText ?? ''`);

      await capture('vacio-antes-del-encargo');
      await execute(`document.querySelector('.empty-state button')?.click()`);
      await waitUntil(() => execute('return !!document.querySelector("#msg") || null'));
      const draft = 'Resume la reunión de hoy; solo es un borrador de prueba.';
      await execute(`const input = document.querySelector('#msg');
        input.value = ${JSON.stringify(draft)}; input.dispatchEvent(new Event('input', { bubbles: true }));`);
      await execute(`document.querySelector('.rail-item[aria-label^="Tareas"]')?.click()`);
      await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas') || null`));
      await execute(`document.querySelector('.empty-state button')?.click()`);
      await waitUntil(() => execute(`return document.querySelector('#msg')?.value === ${JSON.stringify(draft)} || null`));
      assert.equal(await execute('return window.__gallery.sendCount'), 0,
        `${width}px: ir al chat conserva el borrador sin enviarlo`);
      await execute(`document.querySelector('.rail-item[aria-label^="Tareas"]')?.click()`);
      await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas') || null`));

      await execute(`window.__gallery.setTaskListMode('slow');
        [...document.querySelectorAll('.board-wrap > header button')].find((button) => button.textContent.includes('Recargar')).click();`);
      await waitUntil(() => execute(`return window.__gallery.taskListWaiting === 1
        && document.querySelector('.board-wrap')?.innerText.includes('Cargando las tareas del equipo…')`));
      const slowText = await taskListText();
      assert.match(slowText, /Cargando las tareas del equipo/);
      assert.doesNotMatch(slowText, /Todavía no hay tareas/,
        'una lectura lenta no presenta el vacío anterior como resultado confirmado');
      await capture('carga-lenta');
      await execute(`window.__gallery.releaseTaskList('first')`);
      await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas') || null`));

      await execute(`window.__gallery.setTaskListMode('fail');
        [...document.querySelectorAll('.board-wrap > header button')].find((button) => button.textContent.includes('Recargar')).click();`);
      await waitUntil(() => execute(`return document.querySelector('.board-wrap')?.innerText.includes('No se pudieron cargar las tareas') || null`));
      const errorText = await taskListText();
      assert.match(errorText, /No se pudieron cargar las tareas/);
      assert.match(errorText, /Volver a intentarlo/);
      assert.doesNotMatch(errorText, /Todavía no hay tareas/,
        'un error de lectura no presenta un vacío falso');
      await capture('error');
      await execute(` [...document.querySelectorAll('.board-wrap button')]
        .find((button) => button.textContent.includes('Volver a intentarlo')).click();`);
      await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas')
        && window.__gallery.listTasksCalls === 4`));
      await capture('reintento-vacio-confirmado');

      // La primera lectura toma una copia vacía. La lectura posterior a reconectar toma la
      // tarea nueva; se resuelve primero y luego llega la respuesta vacía, ya obsoleta.
      await execute(`window.__gallery.setTaskListMode('slow');
        [...document.querySelectorAll('.board-wrap > header button')].find((button) => button.textContent.includes('Recargar')).click();`);
      await waitUntil(() => execute(`return window.__gallery.taskListWaiting === 1 || null`));
      await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.disconnect().then(done, (e) => done(String(e)));');
      await waitUntil(() => execute(`return document.querySelector('.board-wrap')?.innerText.includes('Conéctate con el servicio de omaBOT') || null`));
      await capture('sin-conexion');
      await execute('window.__gallery.addFirstTask()');
      await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.reconnect().then(done, (e) => done(String(e)));');
      await waitUntil(() => execute('return window.__gallery.taskListWaiting === 2 || null'));
      await execute("window.__gallery.releaseTaskList('last')");
      await waitUntil(() => execute(`return document.getElementById('task-title-tarea-primer-encargo')?.textContent.trim()
        === 'Preparar el primer resumen' || null`));
      await execute("window.__gallery.releaseTaskList('first')");
      await waitUntil(() => execute(`return window.__gallery.taskListWaiting === 0 || null`));
      const reconnected = await execute(`return {
        taskCount: document.querySelectorAll('.board article.card').length,
        title: document.getElementById('task-title-tarea-primer-encargo')?.textContent.trim(),
        empty: document.body.textContent.includes('Todavía no hay tareas'),
        taskListCalls: window.__gallery.listTasksCalls,
      }`);
      assert.deepEqual(reconnected, {
        taskCount: 1, title: 'Preparar el primer resumen', empty: false, taskListCalls: 6,
      }, `${width}px: la lectura vacía antigua no borra el alta de reconexión ni duplica la tarjeta`);
      await capture('primer-encargo-tras-reconexion');

      await execute(`window.__gallery.setTaskListMode('fail');
        [...document.querySelectorAll('.board-wrap > header button')].find((button) => button.textContent.includes('Recargar')).click();`);
      await waitUntil(() => execute(`return document.querySelector('.board-wrap')?.innerText.includes('No se pudo actualizar la lista') || null`));
      const retained = await execute(`return {
        cards: document.querySelectorAll('.board article.card').length,
        title: document.getElementById('task-title-tarea-primer-encargo')?.textContent.trim(),
      }`);
      assert.deepEqual(retained, { cards: 1, title: 'Preparar el primer resumen' },
        `${width}px: un fallo posterior conserva la tarjeta ya cargada`);
      await capture('error-con-tarea-conservada');
    }

    await command('POST', '/url', {
      url: `http://127.0.0.1:${appPort}/e2e/first-hour-gallery.html?screen=tasks&state=en-vivo&run=auditoria`,
    });
    await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas')
      && window.__gallery?.listTasksCalls === 1`));
    await execute('window.__sinRecargar = true');

    const exerciseControls = async (label: string, restore: 'task' | 'none') => {
      const available = await execute(`
        const reload = [...document.querySelectorAll('.board-wrap > header button')]
          .find((button) => button.textContent.includes('Recargar'));
        const chips = [...document.querySelectorAll('.team .chip')];
        const visible = (element) => { const r = element?.getBoundingClientRect(); return !!r && r.width > 0 && r.height > 0; };
        return { reload: visible(reload), chips: chips.length, chipsVisible: chips.every(visible), team: getComputedStyle(document.querySelector('.team')).display };`);
      assert.deepEqual(available, { reload: true, chips: 2, chipsVisible: true, team: 'flex' },
        `${label}: «Recargar» y los dos selectores de actividad están disponibles`);

      const calls = await execute('return window.__gallery.listTasksCalls');
      const reloadFocused = await execute(`
        const button = [...document.querySelectorAll('.board-wrap > header button')]
          .find((item) => item.textContent.includes('Recargar'));
        button.focus();
        const focused = document.activeElement === button;
        button.click();
        return focused;`);
      assert.equal(reloadFocused, true, `${label}: se puede enfocar «Recargar»`);
      await waitUntil(() => execute(`return window.__gallery.listTasksCalls > ${calls} || null`));

      for (const [bot, name] of [['Coordi', 'Coordi'], ['Forja', 'Forja']]) {
        const focused = await execute(`
          const button = document.querySelector('.team .chip[title="Actividad de ${bot}"]');
          button.focus();
          const active = document.activeElement === button;
          button.click();
          return active;`);
        assert.equal(focused, true, `${label}: se puede enfocar la actividad de ${bot}`);
        await waitUntil(() => execute(`return document.querySelector('aside .atitle')?.textContent.trim() === '${name}' || null`));
      }

      await execute(`window.__gallery.${restore === 'task' ? 'selectTask' : 'clearSelection'}()`);
      if (restore === 'task') {
        await waitUntil(() => execute(`return document.querySelector('aside .atitle')?.textContent.trim()
          === 'Añadir el modo oscuro a la página de ayuda' || null`));
      } else {
        await waitUntil(() => execute(`return !document.querySelector('aside .ahead')
          && !!document.querySelector('aside .hint') || null`));
      }
    };

    for (const [index, step] of STEPS.entries()) {
      // La tarea termina en la vista estrecha: es donde «Terminadas» queda más abajo.
      if (step.state === 'merged') await resize(480, 900);
      const state = await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.next().then(done, (e) => done(String(e)));');
      assert.equal(state, step.state);
      const seen = await waitUntil(async () => {
        const value = await card();
        return value && value.column === step.column && value.label === step.label
          && value.who === step.who && value.ci === step.ci ? value : false;
      }, undefined, card);
      assert.deepEqual(
        { visible: seen.visible, open: seen.open, reload: seen.reload, listTasksCalls: seen.listTasksCalls },
        { visible: true, open: true, reload: false, listTasksCalls: 1 },
        `paso ${index} (${step.state}): la tarjeta se ve sin recargar ni volver a pedir la lista`,
      );
      await fits(`paso ${index} (${step.state})`);
      if (step.state === 'in_progress') {
        // En estrecho, cada columna crece con sus tarjetas: nada se monta sobre la siguiente.
        await resize(480, 900);
        const overflowing = await execute(`return [...document.querySelectorAll('.board > .col')]
          .filter((col) => col.scrollHeight > col.clientHeight + 1)
          .map((col) => col.querySelector('h2, summary')?.textContent.trim())`);
        assert.deepEqual(overflowing, [], 'ninguna columna desborda en la vista estrecha');
        await resize(1280, 800);
      }
      if (captures) {
        await mkdir(captures, { recursive: true });
        // Sin mover el tablero antes de la foto: sale lo que dejó la app. Las de 480 de los pasos
        // que no terminan la tarea se toman en el bloque de estrecho, tras su cambio de estado.
        const sizes = step.state === 'merged' ? [[480, 900], [1280, 800]] : [[1280, 800]];
        for (const [width, height] of sizes) {
          await resize(width, height);
          const png = Buffer.from(await command('GET', '/screenshot'), 'base64');
          await writeFile(path.join(captures, `tareas-en-vivo-${index}-${step.state}-${width}.png`), png);
        }
      }
      await resize(1280, 800);
    }

    // Una entrega sin seleccionar abre la sección y conserva el foco en su tarjeta.
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/first-hour-gallery.html?screen=tasks&state=en-vivo` });
    await waitUntil(() => execute(`return window.__gallery?.listTasksCalls === 1 || null`));
    for (const expected of ['pending', 'in_progress']) {
      assert.equal(await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.next().then(done);'), expected);
    }
    await execute('window.__gallery.clearSelection()');
    await waitUntil(() => execute(`return document.getElementById('task-title-tarea-viva') || null`));
    await execute(`document.getElementById('task-title-tarea-viva').focus()`);
    await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.deliver().then(done);');
    await waitUntil(() => execute(`return document.activeElement?.id === 'task-title-tarea-viva' || null`));
    assert.equal(await execute(`return document.getElementById('tasks-done-summary').parentElement.open`), true);

    // La fallida reanudable queda en la segunda página y se comprueba al mostrarla.
    await execute('window.__gallery.showFailedTasks()');
    await waitUntil(() => execute(`return document.getElementById('tasks-other-summary') || null`));
    await execute(`document.getElementById('tasks-other-summary').click()`);
    assert.equal(await execute(`return window.__gallery.resumeChecks.includes('fallida-21')`), false);
    await execute(`document.querySelector('#tasks-other-summary').parentElement.querySelector('button.btn').focus()`);
    await command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [
      { type: 'keyDown', value: '\uE007' }, { type: 'keyUp', value: '\uE007' },
    ] }] });
    await waitUntil(() => execute(`return document.activeElement?.id === 'task-title-fallida-20' || null`));
    await waitUntil(() => execute(`return window.__gallery.resumeChecks.includes('fallida-21') || null`));
    await waitUntil(() => execute(`return [...document.querySelectorAll('[data-task="fallida-21"] button')].some(b => b.textContent.trim() === 'Retomar') || null`));

    await execute('window.__gallery.showFinishedTasks()');
    await waitUntil(() => execute(`return document.getElementById('tasks-done-summary') || null`));
    await execute(`const section = document.getElementById('tasks-done-summary').parentElement; if (!section.open) section.querySelector('summary').click();`);
    await waitUntil(() => execute(`return document.querySelector('#tasks-done-summary').parentElement.querySelector('button.btn') || null`));
    await execute(`document.querySelector('#tasks-done-summary').parentElement.querySelector('button.btn').focus()`);
    await command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [
      { type: 'keyDown', value: '\uE007' }, { type: 'keyUp', value: '\uE007' },
    ] }] });
    await waitUntil(() => execute(`return document.activeElement?.id === 'task-title-terminada-prueba-20' || null`));

    // Cada anchura recarga una galería limpia y fija el viewport antes del evento de entrega.
    // No se redimensiona ni se desplaza entre la entrega y la medición.
    for (const [width, height] of [[1280, 800], [500, 657], [480, 900]]) {
      await resize(width, height);
      await command('POST', '/url', {
        url: `http://127.0.0.1:${appPort}/e2e/first-hour-gallery.html?screen=tasks&state=en-vivo&run=${width}`,
      });
      await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas')
        && window.__gallery?.listTasksCalls === 1`));
      await execute('window.__sinRecargar = true');
      for (const expected of ['pending', 'in_progress']) {
        const state = await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.next().then(done, (e) => done(String(e)));');
        assert.equal(state, expected, `${width} × ${height}: avance ficticio a ${expected}`);
      }
      await waitUntil(async () => {
        const value = await card();
        return value?.column === 'tasks-doing' && value.label === 'en curso' ? value : false;
      }, undefined, card);
      await assertGeometry(`al entrar en «En curso», ${width} × ${height}`);

      const state = await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.deliver().then(done, (e) => done(String(e)));');
      assert.equal(state, 'done');
      const delivered = await waitUntil(async () => {
        const value = await card();
        return value?.column === 'tasks-done' && value.label === 'informe visto' ? value : false;
      }, undefined, card);
      assert.equal(delivered.ci, null, `${width} × ${height}: la entrega no tiene PR ni CI`);
      assert.equal(delivered.listTasksCalls, 1, `${width} × ${height}: la entrega no vuelve a pedir la lista`);
      await assertGeometry(`al entregar sin PR, ${width} × ${height}`);

      if (width === 1280) {
        // Escritorio: si el panel de actividad reduce el tablero a ≤947 px, el contenedor de
        // consulta aplica sus reglas, pero fuera del viewport estrecho el tablero conserva su scroll.
        // Alarga la última columna para que el tablero tenga contenido alto, mide el desplazamiento
        // real, lleva el scroll al máximo y restaura el estilo antes de devolver el resultado.
        const desktop = await execute(`
          const board = document.querySelector('.board');
          const wrap = document.querySelector('.board-wrap');
          const cols = board ? [...board.querySelectorAll('.col')] : [];
          const last = cols[cols.length - 1];
          if (!board || !wrap || !last) return null;
          const wrapWidth = wrap.getBoundingClientRect().width;
          const lastMinHeight = last.style.minHeight;
          last.style.minHeight = '1600px';
          try {
            const scrollable = board.scrollHeight > board.clientHeight + 1;
            board.scrollTop = board.scrollHeight;
            const scrolled = board.scrollTop;
            const boardRect = board.getBoundingClientRect();
            const lastRect = last.getBoundingClientRect();
            return {
              wrapWidth,
              scrollable,
              scrolled,
              lastEndInside: lastRect.bottom <= boardRect.bottom + 1 && lastRect.bottom > boardRect.top,
            };
          } finally {
            last.style.minHeight = lastMinHeight;
            board.scrollTop = 0;
          }`);
        assert.ok(desktop, `${width} × ${height}: hay tablero, tarjetas y columna para medir`);
        assert.ok(desktop.wrapWidth > 0 && desktop.wrapWidth <= 947,
          `${width} × ${height}: con el panel de actividad el contenedor mide ${desktop.wrapWidth} px (≤ 947)`);
        assert.equal(desktop.scrollable, true,
          `${width} × ${height}: con contenido alto el tablero de escritorio sigue siendo desplazable`);
        assert.ok(desktop.scrolled > 0,
          `${width} × ${height}: el scroll del tablero sube de 0 al bajar (${desktop.scrolled} px)`);
        assert.equal(desktop.lastEndInside, true,
          `${width} × ${height}: al final del scroll, el final de la última columna queda dentro del tablero`);
      }

      if (width === 480) {
        // Con PR y CI, tras cada estado, la tarjeta elegida se ve entera a 480 × 900 sin que el
        // tablero se desplace por dentro. Es una carga nueva de la galería: la de arriba ya avanzó.
        await command('POST', '/url', {
          url: `http://127.0.0.1:${appPort}/e2e/first-hour-gallery.html?screen=tasks&state=en-vivo&run=${width}-estados`,
        });
        await waitUntil(() => execute(`return document.body.textContent.includes('Todavía no hay tareas')
          && window.__gallery?.listTasksCalls === 1`));
        await execute('window.__sinRecargar = true');
        for (const [index, step] of STEPS.slice(0, 4).entries()) {
          const reached = await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.next().then(done, (e) => done(String(e)));');
          assert.equal(reached, step.state, `${width} × ${height}: avance ficticio a ${step.state}`);
          await waitUntil(async () => {
            const value = await card();
            return value?.column === step.column && value.label === step.label ? value : false;
          }, undefined, card);
          await narrowCard(`tras «${step.label}», ${width} × ${height}`);
          if (captures) {
            await mkdir(captures, { recursive: true });
            const png = Buffer.from(await command('GET', '/screenshot'), 'base64');
            await writeFile(path.join(captures, `tareas-en-vivo-${index}-${step.state}-${width}.png`), png);
          }
        }
        await assertGeometry(`al llegar a «${STEPS[3].label}», ${width} × ${height}`);
      }

      if (width === 500) {
        await exerciseControls('con tarea seleccionada y entrega', 'task');
        await execute('window.__gallery.clearSelection()');
        await waitUntil(() => execute(`return !document.querySelector('aside .ahead')
          && !!document.querySelector('aside .hint') || null`));
        await exerciseControls('sin selección y con entrega', 'none');
        const unselected = await waitUntil(() => execute(`
          const team = document.querySelector('.team');
          const header = document.querySelector('.board-wrap > header');
          const reload = [...(header?.querySelectorAll('button') ?? [])].find((button) => button.textContent.includes('Recargar'));
          const rect = (element) => element?.getBoundingClientRect();
          return !document.querySelector('aside .ahead') && !!document.querySelector('aside .hint')
            && getComputedStyle(team).display !== 'none' && rect(team).height > 0
            && [...team.querySelectorAll('.chip')].length === 2
            && !!reload && rect(reload).width > 0 && rect(reload).height > 0 ? true : null;`));
        assert.equal(unselected, true, 'sin selección y con entrega se conservan Actividad por bot y «Recargar»');
      }
    }

    // Con otras terminadas más recientes por delante, la tarjeta seguida se lleva a la vista sin
    // desplazamiento manual: 19 (queda en el puesto 20, dentro de la página) y 20 (fuera de la
    // página, se ancla la primera). A 1280 las columnas se apilan; a 1900 caben las cinco y
    // «Terminadas» tiene alto máximo con su propio desplazamiento.
    for (const [width, height] of [[1280, 800], [1900, 1000]]) {
      for (const [previas, position] of [[19, 20], [20, 1], [25, 1]]) {
        await resize(width, height);
        await command('POST', '/url', {
          url: `http://127.0.0.1:${appPort}/e2e/first-hour-gallery.html?screen=tasks&state=en-vivo&previas=${previas}`,
        });
        await waitUntil(() => execute(`return !!document.getElementById('task-title-tarea-viva')
          && !!document.querySelector('aside .atitle') && window.__gallery?.listTasksCalls === 1`));
        await execute('window.__sinRecargar = true');
        while (await executeAsync('const done = arguments[arguments.length - 1]; window.__gallery.next().then(done, (e) => done(String(e)));')) { /* siguiente paso */ }
        const when = `${width} px, ${previas} terminadas por delante`;
        const seen = await waitUntil(() => execute(`
          const title = document.getElementById('task-title-tarea-viva');
          const article = title?.closest('article');
          const details = article?.closest('details');
          if (!details?.open || article.querySelector('.state')?.textContent.trim() !== 'fusionada') return null;
          const inside = (inner, outer) => inner.top >= outer.top - 1 && inner.bottom <= outer.bottom + 1
            && inner.left >= outer.left - 1 && inner.right <= outer.right + 1;
          const t = title.getBoundingClientRect();
          const inBoard = inside(t, document.querySelector('.board').getBoundingClientRect());
          const inSection = inside(t, details.getBoundingClientRect());
          if (!inBoard || !inSection) return null;
          return {
            position: [...details.querySelectorAll('article')].indexOf(article) + 1,
            copies: details.querySelectorAll('#task-title-tarea-viva').length,
            sectionScrolls: details.scrollHeight > details.clientHeight + 1,
            reload: !window.__sinRecargar,
            listTasksCalls: window.__gallery.listTasksCalls,
          };`), undefined, () => execute(`
          const title = document.getElementById('task-title-tarea-viva');
          const details = title?.closest('details');
          return { open: details?.open, title: title?.getBoundingClientRect().toJSON(),
            board: document.querySelector('.board').getBoundingClientRect().toJSON(),
            section: details?.getBoundingClientRect().toJSON() };`));
        assert.equal(seen.position, position, `${when}: puesto en «Terminadas»`);
        assert.equal(seen.copies, 1, `${when}: la tarjeta aparece una sola vez`);
        assert.deepEqual({ reload: seen.reload, listTasksCalls: seen.listTasksCalls }, { reload: false, listTasksCalls: 1 },
          `${when}: sin recargar ni volver a pedir la lista`);
        if (captures) {
          const png = Buffer.from(await command('GET', '/screenshot'), 'base64');
          await writeFile(path.join(captures, `tareas-terminada-tras-${previas}-${width}.png`), png);
        }
        if (width === 1900 && previas === 19) assert.ok(seen.sectionScrolls, 'a 1900 «Terminadas» desplaza por dentro');
      }
    }
  } finally {
    if (session && driver?.exitCode === null) {
      try {
        const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7);
        if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' });
      } catch { /* ChromeDriver se cierra a continuación. */ }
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
      if (value !== false && value !== null) return value as T;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  const detail = diagnose ? await diagnose().then((d) => JSON.stringify(d), () => 'sin diagnóstico') : '';
  throw new Error(`Se agotó la espera${lastError ? `: ${lastError}` : ''}${detail ? ` · ${detail}` : ''}`);
}
