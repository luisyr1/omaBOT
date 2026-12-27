// Vistas de trabajo en un navegador real con datos ficticios (tests/fixtures/work-views.ts):
// resolver en «Te necesita» deja la lista al día al instante aunque la tarjeta se vea salir, la
// tarea viaja a su columna sin perder el foco, el comentario del documento queda a la altura de su
// texto, el gráfico de Uso tiene tabla equivalente y, con movimiento reducido, no se anima nada.
// Con OMABOT_WORK_VIEWS_CAPTURES=<carpeta> guarda una captura por vista, piel y ancho.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer as createNetServer, type AddressInfo } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('Vistas de trabajo: movimiento, continuidad y equivalentes accesibles', { timeout: 180_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_WORK_VIEWS_CAPTURES;
  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  let driver: ReturnType<typeof spawn> | undefined;
  let session = '';
  let driverPort = 0;
  try {
    try {
      await vite.listen();
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
      t.skip('El entorno bloquea el puerto local que necesita la prueba de navegador');
      return;
    }
    const appPort = (vite.httpServer?.address() as AddressInfo).port;
    driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, {
        method, ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    const until = async (check: () => Promise<unknown>, what: string) => {
      const deadline = Date.now() + 15_000;
      while (Date.now() < deadline) {
        if (await check().catch(() => false)) return;
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
      throw new Error(`Tiempo agotado: ${what}`);
    };
    await until(async () => (await wd('GET', '/status')).ready, 'chromedriver');
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
      prefs: { 'intl.accept_languages': 'es-ES,es' },
      args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars'],
    } } } })).sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const cdp = (cmd: string, params: unknown) => command('POST', '/goog/cdp/execute', { cmd, params });
    const run = <T = any>(script: string): Promise<T> => command('POST', '/execute/sync', { script, args: [] });
    const runAsync = <T = any>(script: string): Promise<T> => command('POST', '/execute/async', { script, args: [] });
    const open = async (query: string, width = 1280, height = 860) => {
      await cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/work-views.html?${query}` });
      await until(() => run('return !!window.__work?.ready'), query);
    };
    const noOverflow = async (what: string) => assert.equal(
      await run('return document.documentElement.scrollWidth <= innerWidth'), true, `${what}: sin desbordamiento horizontal`);
    /** Con `OMABOT_WORK_VIEWS_CAPTURES`, guarda la vista. */
    const capture = async (name: string) => {
      const dir = process.env.OMABOT_WORK_VIEWS_CAPTURES;
      if (!dir) return;
      await mkdir(dir, { recursive: true });
      await writeFile(path.join(dir, `${name}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
    };
    const settled = () => until(() => run(`return document.getAnimations().every((a) => a.playState !== 'running')`), 'fin del movimiento');

    await t.test('Te necesita: al resolver, la lista cambia ya y solo sale una copia muda', async () => {
      await open('view=inbox');
      await settled();
      // Tras la decisión, en el primer cambio de la lista: sin esperar a que acabe el movimiento.
      const moment = await runAsync<{ keys: string[]; ghosts: number; mute: boolean; arrives: boolean }>(`
        const done = arguments[arguments.length - 1];
        const list = document.querySelector('ul.list');
        new MutationObserver((_, observer) => {
          const keys = [...list.querySelectorAll('[data-attention-key]')].map((el) => el.dataset.attentionKey);
          if (keys.length !== 4) return;
          observer.disconnect();
          requestAnimationFrame(() => {
            const ghosts = [...document.querySelectorAll('[data-leaving]')];
            // Los datos se releen tras responder: el viaje de la siguiente no debe cortarse por eso.
            const travel = list.querySelector('[data-attention-key]').getAnimations()[0];
            const result = { keys, ghosts: ghosts.length,
              mute: ghosts.every((el) => el.inert && el.getAttribute('aria-hidden') === 'true' && !el.querySelector('[id], [data-approval-ids]')) };
            (travel ? travel.finished.then(() => true, () => false) : Promise.resolve(false)).then((arrives) => done({ ...result, arrives }));
          });
        }).observe(list, { childList: true });
        document.querySelector('[data-keyboard-decision="approve"]').click();`);
      assert.deepEqual(moment.keys, ['question:q2', 'task_failed:t9:1:1', 'proposal:r1', 'disk_low']);
      assert.deepEqual([moment.ghosts, moment.mute, moment.arrives], [1, true, true]);
      await until(() => run(`return !document.querySelector('[data-leaving]')`), 'la copia se retira');
      assert.equal(await run(`return document.activeElement.closest('[data-attention-key]')?.dataset.attentionKey`), 'question:q2',
        'el foco sigue en la siguiente');
    });

    await t.test('Te necesita vacía: calma con mascota y sin repetir el aviso de la cabecera', async () => {
      await open('view=inbox&state=vacio');
      await until(() => run(`return document.querySelector('.calm .mascot')`), 'reposo');
      assert.equal(await run(`return document.body.textContent.split('Nada pendiente.').length - 1`), 1);
    });

    await t.test('Te necesita: una tarea que omaBOT paró se retoma desde su tarjeta (#1649)', async () => {
      await open('view=inbox&state=parada');
      await settled();
      const card = await run<string>(`return document.querySelector('[data-attention-key]').textContent`);
      assert.match(card, /Tarea parada/);
      assert.match(card, /Preparar el informe de ventas de noviembre/);
      assert.match(card, /nadie contestó a los dos avisos/);
      assert.doesNotMatch(card, /no pudo terminar|Pedírselo a/, 'no es una tarea fallida');
      await capture('tarea-parada');
      await run(`[...document.querySelectorAll('.actions button')].find((b) => b.textContent.trim() === 'Retomar').click()`);
      await until(() => run(`return window.__work.calls.some((c) => c.type === 'resume_task' && c.task_id === 't1')`), 'retomar');
      await until(() => run(`return !document.querySelector('[data-attention-key]')`), 'la tarjeta se retira');
    });

    await t.test('Uso: cuántos turnos pidió la persona y cuántos salieron solos (#1649)', async () => {
      await open('view=usage', 1280, 1500);
      await until(() => run(`return document.querySelector('.figures')?.textContent.includes('26 pedidos por ti, 62 automáticos')`), 'resumen');
      await run(`[...document.querySelectorAll('summary')].find((s) => s.textContent.includes('Quién pidió')).click()`);
      const who = await run<string>(`return document.querySelector('.asked').innerText`);
      assert.match(who, /Nora: 14 pedidos por ti · 22 automáticos \(16 por avisos de omaBOT, 6 por novedades de la forja\)/);
      await settled();
      await noOverflow('uso');
      await capture('uso-quien-pidio');
    });

    await t.test('Tareas: la tarjeta viaja a su columna, avanza y conserva el foco', async () => {
      await open('view=tasks', 1500);
      await settled();
      const steps = (id: string) => run<number>(`return document.querySelector('[data-task="${id}"]').querySelectorAll('.steps .on').length`);
      assert.equal(await steps('t1'), 2);
      const moving = await runAsync<boolean>(`
        const done = arguments[arguments.length - 1];
        document.getElementById('task-title-t1').focus();
        window.__work.setTask('t1', { state: 'in_review', pr_number: 50 });
        requestAnimationFrame(() => requestAnimationFrame(() =>
          done(document.querySelector('[data-task="t1"]').getAnimations().length > 0)));`);
      assert.equal(moving, true, 'la tarjeta viaja');
      await settled();
      assert.equal(await run(`return document.querySelectorAll('[data-leaving]').length`), 0, 'al llegar solo queda la tarjeta real');
      assert.equal(await run(`return document.querySelector('[data-task="t1"]').closest('.col').querySelector('h2').id`), 'tasks-review');
      assert.equal(await steps('t1'), 3);
      assert.equal(await run('return document.activeElement.id'), 'task-title-t1');
    });

    await t.test('Tareas: el aviso de enlace y la mascota siguen el idioma en vivo', async () => {
      await open('view=tasks', 1500);
      await run(`__work.store.plugins = [{ enabled: true, kind: 'gitea', config: { base_url: 'https://example.invalid' } }]`);
      await run(`document.querySelector('[data-task="t3"] a[href$="/issues/31"]').click()`);
      const notice = '.board-message[role="alert"]';
      await until(() => run(`return document.querySelector('${notice}')`), 'aviso de enlace');
      for (const [lang, prefix, pet] of [
        ['es', 'No se pudo abrir el enlace', /^Mascota /],
        ['en', 'Could not open the link', / mascot, /],
      ] as const) {
        await run(`__work.languagePreference.set('${lang}')`);
        assert.equal(await run(`return document.querySelector('${notice}').textContent.trim()`), `${prefix}: E42 {error} || ??`);
        assert.match(await run(`return document.querySelector('.team svg').getAttribute('aria-label')`), pet);
        await capture(`enlace-${lang}`);
      }
      assert.equal(await run(`return __work.calls.filter(c => c.type === 'open_url').length`), 1);
    });

    await t.test('Tareas: dentro de cada una se ve dónde está su bot y desde cuándo', async () => {
      const where = async (id: string) => {
        await open(`view=tasks&task=${id}`, 1500);
        await until(() => run(`return document.querySelector('aside .where')`), `sitio del bot en ${id}`);
        return run<string>(`return document.querySelector('aside .where').innerText`);
      };
      const stopped = await where('t1');
      assert.match(stopped, /Bruno está parado desde hace 23 min/);
      assert.match(stopped, /worktrees\/t1/);
      if (captures) {
        await mkdir(captures, { recursive: true });
        for (const skin of ['noche', 'grafito', 'calido']) for (const width of [1500, 480]) {
          await open(`view=tasks&task=t1&skin=${skin}`, width);
          await until(() => run(`return document.querySelector('aside .where')`), 'sitio del bot');
          await run(`document.querySelector('aside .where').scrollIntoView({ block: 'center' })`);
          await settled();
          await noOverflow(`bot parado (${skin}, ${width})`);
          await writeFile(path.join(captures, `parado-${skin}-${width}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
        }
      }
      assert.match(await where('t3'), /Iris está ahora en otra tarea, «Avisar cuando falle una copia», desde hace 6 min/);
      assert.match(await where('t5'), /Nora trabaja en esta tarea desde hace 4 min/);
    });

    await t.test('Rutinas: horario en palabras e interruptor que dice su estado', async () => {
      await open('view=routines');
      await until(() => run(`return document.querySelectorAll('.routine').length === 4`), 'lista');
      const text = await run<string>(`return document.querySelector('.routine-list').textContent`);
      for (const phrase of ['De lunes a viernes a las 08:30', 'Cada día a las 07:15 y 19:15', 'Mañana a las 08:30']) assert.ok(text.includes(phrase), phrase);
      assert.doesNotMatch(text, /Cron/);
      const toggle = `document.querySelector('[role="switch"][aria-label="Activación de Resumen de la mañana"]')`;
      await run(`${toggle}.click()`);
      await until(() => run(`return ${toggle}.getAttribute('aria-checked') === 'false' && ${toggle}.textContent.includes('Inactiva')`), 'desactivada');
    });

    await t.test('Uso: el gráfico por día cuenta lo mismo que su tabla', async () => {
      await open('view=usage');
      await run(`[...document.querySelectorAll('[role="tab"]')].find((tab) => tab.textContent.includes('Esta semana')).click()`);
      await until(() => run(`return document.querySelector('.plot svg')`), 'gráfico');
      const chart = await run(`return { days: document.querySelectorAll('.plot .hit').length, columns: document.querySelectorAll('.plot .column').length,
        rows: document.querySelector('.plot').closest('.card').querySelectorAll('tbody tr').length,
        description: document.getElementById(document.querySelector('.plot svg').getAttribute('aria-describedby')).textContent }`);
      assert.deepEqual([chart.days, chart.columns, chart.rows], [7, 6, 6], 'el día sin turnos es un hueco, no una barra');
      assert.match(chart.description, /610 k/);
    });

    await t.test('Documento: el comentario queda junto a su texto y su marca se señala', async () => {
      await open('view=pages', 1280, 1100);
      await until(() => run(`return document.querySelector('.page-list button')`), 'páginas');
      await run(`localStorage.clear(); document.querySelector('.page-list button').click()`);
      const click = (label: string) => until(() => run(`const b = [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === '${label}'); b?.click(); return !!b;`), label);
      await click('Revisar');
      await until(() => run(`return document.querySelector('#document-draft-text')`), 'editor');
      await run(`const editor = document.querySelector('#document-draft-text'); const at = editor.value.indexOf('240 €');
        editor.focus(); editor.setSelectionRange(at, at + 5);
        const note = document.querySelector('#document-draft-note'); note.value = '¿Con IVA?'; note.dispatchEvent(new Event('input', { bubbles: true }));`);
      await click('Comentar selección');
      await until(() => run(`return document.querySelector('.comments li')`), 'comentario');
      await settled();
      const place = await run(`const mark = document.querySelector('.doc mark').getBoundingClientRect(); const card = document.querySelector('.comments li').getBoundingClientRect();
        return { quote: document.querySelector('.doc mark').textContent, apart: Math.abs(card.top - mark.top), beside: card.left > mark.right };`);
      assert.equal(place.quote, '240 €');
      assert.equal(place.beside, true);
      assert.ok(place.apart < 40, `la tarjeta está a la altura del texto (${place.apart}px)`);
      await run(`document.querySelector('.comments li button').focus()`);
      await until(() => run(`return document.querySelector('.doc mark.active') && document.querySelector('svg.link path')`), 'enlace con el texto');
    });

    await t.test('Páginas a 480 px: Tab recorre la tabla y la tasa de la revisión abierta', async () => {
      await open('view=pages&state=campaign', 480);
      await until(() => run("return !!document.querySelector('.page-list button')"), 'campaña');
      await run("document.querySelector('.page-list button').click()");
      await until(() => run("return document.activeElement.matches('article h3')"), 'título de la página');
      const tabTo = async (selector: string) => {
        await command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [
          { type: 'keyDown', value: '\uE004' }, { type: 'keyUp', value: '\uE004' },
        ] }] });
        assert.equal(await run(`const el = document.activeElement;
          return el.matches('${selector}:focus-visible') && parseFloat(getComputedStyle(el).outlineWidth) > 0`), true, selector);
      };
      await tabTo('.md-table');
      await tabTo('.campaign-chart');
      const snapshot = () => run(`
        const chart = document.querySelector('.campaign-chart');
        return [document.querySelector('article .version').textContent.trim(),
          document.querySelector('tbody tr:nth-child(2) td:nth-child(2)').textContent,
          chart.querySelector('strong').textContent.trim(), chart.querySelector('span').textContent.replaceAll('.', '').trim(),
          chart.querySelector('meter')?.value ?? null];
      `);
      const refresh = async (version: number) => {
        await run(`[...document.querySelectorAll('.pages button')].find(b => b.textContent.trim() === 'Actualizar').click()`);
        await until(() => run(`return document.querySelector('article .version').textContent.trim() === 'Revisión ${version}'`), 'actualización');
      };
      const metadata = () => run(`
        const paragraph = document.querySelector('article .markdown > p.h + p');
        return paragraph && paragraph.getClientRects().length && getComputedStyle(paragraph).visibility === 'visible'
          ? paragraph.innerText.trim() : null;
      `);
      const campaignFits = async () => {
        await noOverflow('campaña');
        assert.equal(await run(`const elements = ['.pages', '.campaign-chart', 'article .markdown > p.h + p']
          .map(selector => document.querySelector(selector));
          return elements.every(el => el && el.scrollWidth <= el.clientWidth);`), true);
      };
      assert.deepEqual(await snapshot(), ['Revisión 1', '40', 'Tasa de clics · 4,00 %', '40 clics · 1000 impresiones', 4]);
      assert.equal(await metadata(), 'Fuente: ventas.csv, fila 2. Fecha: 2026-01-01. Unidad: impresiones y clics.');
      assert.equal(await run("return !!document.querySelector('article img, article script')"), false);
      await campaignFits();
      await refresh(2);
      assert.deepEqual(await snapshot(), ['Revisión 2', '50', 'Tasa de clics · 5 %', '50 clics · 1000 impresiones', 5]);
      assert.equal(await metadata(), 'Fuente: muestra-febrero.csv, fila 3. Fecha: 2026-02-02. Unidad: impresiones y clics diarios.');
      await campaignFits();
      await refresh(3);
      assert.deepEqual(await snapshot(), ['Revisión 3', '0', 'Tasa de clics · Sin dato', '0 clics · 0 impresiones', null]);
      assert.equal(await metadata(), 'Fuente: muestra-marzo.csv, fila 4. Fecha: 2026-03-03. Unidad: impresiones y clics semanales.');
      assert.match(await run("return document.querySelector('.campaign-chart').innerText"), /sin una base de impresiones/);
      await campaignFits();
    });

    await t.test('Con movimiento reducido no se anima nada', async () => {
      await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
      try {
        for (const query of ['view=inbox', 'view=tasks', 'view=usage', 'view=routines']) {
          await open(query);
          // Las mascotas conservan su animación en pausa, sin reloj; nada debe estar en marcha.
          assert.equal(await run(`return document.getAnimations().filter((a) => a.playState === 'running' && a.effect.getComputedTiming().duration > 0).length`), 0, query);
        }
        await open('view=inbox');
        await run(`document.querySelector('[data-keyboard-decision="approve"]').click()`);
        await until(() => run(`return document.querySelectorAll('[data-attention-key]').length === 4`), 'resuelta');
        assert.equal(await run(`return document.querySelectorAll('[data-leaving]').length`), 0, 'sin copia que se vaya');
      } finally {
        await cdp('Emulation.setEmulatedMedia', { features: [] });
      }
    });

    await t.test('Las tres pieles caben a 1280 y a 480 px', async () => {
      for (const view of ['inbox', 'tasks', 'routines', 'usage', 'approvals', 'work', 'minutes', 'pages']) {
        for (const [skin, width] of [['noche', 1280], ['grafito', 480], ['calido', 480]] as const) {
          await open(`view=${view}&skin=${skin}`, width);
          await noOverflow(`${view} (${skin}, ${width})`);
          if (!captures) continue;
          await settled();
          await mkdir(captures, { recursive: true });
          await writeFile(path.join(captures, `${view}-${skin}-${width}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
        }
      }
    });
  } finally {
    if (session) await fetch(`http://127.0.0.1:${driverPort}/session/${session}`, { method: 'DELETE' }).catch(() => undefined);
    driver?.kill();
    await vite.close();
  }
});

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createNetServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address() as AddressInfo;
      server.close(() => resolve(port));
    });
  });
}
