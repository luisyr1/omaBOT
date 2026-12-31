// Propuestas del bot en su sitio, en la hoja y en la presentación, con los componentes reales y datos ficticios:
// lo de antes tachado, decidir ahí mismo, saltar con el teclado, conflictos, doble pulsación y borradores de main.
// Con OMABOT_PROPOSALS_CAPTURES=<carpeta> guarda capturas en las tres pieles, un tema claro y a 480 px.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer as createNetServer, type AddressInfo } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const TAB = '\uE004';
const ENTER = '\uE007';
const SHIFT = '\uE008';
const ESCAPE = '\uE00C';
const F8 = '\uE038';

test('Propuestas en su sitio: hoja y presentación', { timeout: 300_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_PROPOSALS_CAPTURES;
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let session = '';
  let driverPort = 0;
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
      t.skip('El entorno bloquea el puerto local que necesita la prueba');
      return;
    }
    const appPort = (vite.httpServer?.address() as AddressInfo).port;
    driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    const until = async (check: () => Promise<unknown>, what: string) => {
      const deadline = Date.now() + 15_000;
      while (Date.now() < deadline) {
        if (await check().catch(() => false)) return;
        await new Promise((resolve) => setTimeout(resolve, 40));
      }
      throw new Error(`Tiempo agotado: ${what}`);
    };
    await until(async () => (await wd('GET', '/status')).ready, 'chromedriver');
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
      args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars'],
    } } } })).sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const cdp = (cmd: string, params: unknown) => command('POST', '/goog/cdp/execute', { cmd, params });
    const run = <T = any>(script: string, ...args: unknown[]): Promise<T> => command('POST', '/execute/sync', { script, args });
    const press = (...keys: string[]) => command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [
      ...keys.map((value) => ({ type: 'keyDown', value })), ...[...keys].reverse().map((value) => ({ type: 'keyUp', value }))] }] });
    const open = async (kind: 'spreadsheet' | 'presentation', query = '', width = 1180, height = 900, keep = false) => {
      await cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
      const url = `http://127.0.0.1:${appPort}/tests/fixtures/${kind}-draft.html?${query}`;
      if (!keep) { await command('POST', '/url', { url }); await run('localStorage.clear(); window.onbeforeunload = null'); }
      await command('POST', '/url', { url });
      await until(() => run(`return document.querySelector('#cell-1-1, article')`), kind);
    };
    const click = (label: string) => until(() => run(`const b = [...document.querySelectorAll('button')].find((b) => !b.disabled && (b.getAttribute('aria-label') ?? b.textContent).trim().startsWith(arguments[0])); b?.click(); return !!b`, label), label);
    const text = (selector: string) => run<string>(`return document.querySelector(arguments[0])?.textContent.replace(/\\s+/g, ' ').trim() ?? ''`, selector);
    const cell = (id: string) => run<string>(`return document.getElementById('cell-' + arguments[0])?.value ?? null`, id);
    const type = (selector: string, value: string) => run(`const e = document.querySelector(arguments[0]); e.value = arguments[1]; e.dispatchEvent(new Event('input', { bubbles: true }))`, selector, value);
    const boxes = () => run<string[]>(`return [...document.querySelectorAll('[data-change]')].map((box) => box.getAttribute('aria-label'))`);
    const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
    /** Entre dos decisiones hace falta medio segundo. */
    const breathe = () => wait(560);
    const focused = () => run<string>(`return document.activeElement.getAttribute('aria-label') ?? document.activeElement.id`);
    const settled = () => until(() => run(`return document.getAnimations().every((a) => a.playState !== 'running')`), 'fin del movimiento');
    const shoot = async (name: string) => {
      if (!captures) return;
      await settled();
      await mkdir(captures, { recursive: true });
      await writeFile(path.join(captures, `${name}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
    };
    const fits = async (what: string) => assert.equal(await run('return document.documentElement.scrollWidth <= innerWidth'), true, `${what}: sin desbordamiento`);

    const SHEET = 'caso=presupuesto';
    const PROPOSAL = 'Concepto,Proveedor,Unidades,Precio,Total\nSillas,Taller Norte,14,40,=C2*D2\nMesas,Taller Norte,4,150,=C3*D3\nCortinas,Tejidos Sur,3,45,=C4*D4\nLámparas,Luz Clara,6,"32,5",=C5*D5\nTransporte,Ruta Sur,1,90,=C6*D6\nTotal,,,,=SUM(E2:E6)*2';
    const send = async () => { await click('Enviar cambios al chat'); await until(() => run(`return document.body.textContent.includes('Revisión enviada al chat')`), 'enviada'); };
    const answer = async (body: string) => {
      await run(`window.__spreadsheetDraftTest.reply('\`\`\`csv\\n' + arguments[0] + '\\n\`\`\`')`, body);
      await click('Traer respuesta del bot');
      await until(async () => (await boxes()).length > 0, 'propuesta');
    };

    await t.test('hoja: cada cambio en su celda o fila, con teclado y contador', async () => {
      await open('spreadsheet', SHEET);
      await send();
      await answer(PROPOSAL);
      assert.deepEqual(await boxes(), ['Cambio 1 de 6: C2', 'Cambio 2 de 6: fila nueva tras la 3', 'Cambio 3 de 6: D4', 'Cambio 4 de 6: E4', 'Cambio 5 de 6: fila 5', 'Cambio 6 de 6: E7']);
      assert.equal(await focused(), 'Cambio 1 de 6: C2', 'el foco va al cambio, no a su botón');
      assert.equal(await cell('1-2'), '12', 'nada se aplica al llegar');
      assert.match(await run(`return getComputedStyle(document.getElementById('cell-1-2')).textDecorationLine`), /line-through/);
      assert.match(await text('[data-change="6"]'), /=SUM\(E2:E6\)\*2 ?Da \d+ con todos los cambios; solo con este, 3200; antes, 1600/);
      await shoot('hoja-noche');
      await press(ENTER);
      assert.equal((await boxes()).length, 6, 'Intro sobre el cambio no decide nada');
      await press(F8);
      assert.equal(await focused(), 'Cambio 2 de 6: fila nueva tras la 3');
      assert.match(await text('.proposal-bar .count'), /^2 de 6$/);
      await press(SHIFT, F8);
      await press(SHIFT, F8);
      assert.equal(await focused(), 'Cambio 6 de 6: E7', 'da la vuelta');
      await press(F8);
      await press(TAB);
      assert.equal(await focused(), 'Aceptar: C2');
      await press(ENTER);
      await until(async () => await cell('1-2') === '14', 'aceptado');
      assert.equal(await focused(), 'Cambio 1 de 5: fila nueva tras la 3', 'sigue en el siguiente');
      await breathe();
      await click('Aceptar: fila nueva');
      await until(async () => await cell('3-0') === 'Cortinas', 'la fila entra en su sitio');
      assert.equal(await cell('4-0'), 'Lámparas');
      await breathe();
      await click('Rechazar: fila 6');
      await until(async () => (await boxes()).length === 3, 'fila conservada');
      assert.equal(await cell('5-0'), 'Alfombra');
      assert.equal(await run('return window.__spreadsheetDraftTest.calls.length'), 1, 'decidir no envía nada');
    });

    await t.test('hoja: «Aceptar todo» enseña antes lo que va a cambiar y se puede volver atrás', async () => {
      await open('spreadsheet', SHEET);
      await send();
      await answer(PROPOSAL);
      await click('Aceptar todo');
      await until(() => run(`return document.activeElement.getAttribute('role') === 'alertdialog'`), 'confirmación');
      await shoot('hoja-aceptar-todo');
      assert.equal(await run(`return document.querySelectorAll('.confirm li').length`), 6);
      assert.match(await text('.confirm'), /Historial local/);
      await press(ENTER);
      assert.equal(await cell('1-2'), '12', 'Intro sobre la pregunta no confirma');
      await press(ESCAPE);
      assert.equal(await run(`return document.activeElement.textContent.trim()`), 'Aceptar todo', 'Escape vuelve al botón');
      await breathe();
      await click('Aceptar todo');
      // Si algo cambia con la pregunta abierta, no se aplica lo que ya no es lo que se enseñó.
      await type('#cell-1-2', '13');
      await until(() => run(`return !document.querySelector('.confirm') && document.body.textContent.includes('Algo ha cambiado mientras decidías')`), 'pregunta retirada');
      await type('#cell-1-2', '12');
      await breathe();
      await click('Aceptar todo');
      await breathe();
      await click('Sí, aceptar 6 cambios');
      await until(async () => await cell('6-4') === '=SUM(E2:E6)*2', 'todo aplicado');
      assert.equal(await cell('5-0'), 'Transporte');
      assert.match(await text('.proposal-bar'), /Todo decidido: 6 aceptados y 0 rechazados/);
      await run(`[...document.querySelectorAll('.revisions li')].find((li) => li.textContent.includes('Antes de aceptar 6 cambios del bot')).querySelector('button').click()`);
      await until(async () => await cell('5-0') === 'Transporte' && await cell('4-0') === 'Alfombra' && await cell('1-2') === '12', 'restaurada');
    });

    await t.test('hoja: lo que tocaste después de pedirlo es un conflicto y no se pisa', async () => {
      await open('spreadsheet', SHEET);
      await send();
      await type('#cell-1-2', '20');
      await type('#cell-4-3', '199');
      await answer(PROPOSAL);
      assert.match((await boxes())[0], /C2, en conflicto/);
      assert.match(await text('[data-change="1"]'), /Has cambiado esta celda después.*12.*14/);
      assert.match(await text('.proposal-bar'), /2 cambios chocan/);
      assert.equal(await run(`return document.querySelectorAll('.conflict [data-proposal-action]').length`), 0, 'no se puede aceptar');
      await shoot('hoja-conflicto');
      await click('Aceptar todo');
      await breathe();
      await click('Sí, aceptar 4 cambios');
      await until(async () => (await boxes()).length === 2, 'quedan los conflictos');
      assert.equal(await cell('1-2'), '20');
      assert.equal(await cell('5-3'), '199', 'la fila editada no se quita');
      await breathe();
      await click('Descartar la propuesta: C2');
      await until(async () => (await boxes()).length === 1, 'descartado');
      assert.equal(await cell('1-2'), '20');
    });

    await t.test('hoja: ni el doble clic ni Intro mantenido deciden dos cambios', async () => {
      await open('spreadsheet', '');
      await type('#sheet-proposal', 'A,B,C\nD,E,F');
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 6, 'seis celdas');
      const at = await run(`const r = document.querySelector('[data-proposal-action]').getBoundingClientRect(); return { x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) }`);
      await command('POST', '/actions', { actions: [{ type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' }, actions: [{ type: 'pointerMove', duration: 0, ...at },
        ...[0, 1, 2].flatMap(() => [{ type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 }, { type: 'pause', duration: 60 }])] }] });
      assert.equal((await boxes()).length, 5);
      await breathe();
      await press(F8);
      await press(TAB);
      assert.match(await focused(), /^Aceptar/);
      const enter = { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' };
      await cdp('Input.dispatchKeyEvent', enter);
      for (let i = 0; i < 5; i += 1) { await wait(40); await cdp('Input.dispatchKeyEvent', { ...enter, autoRepeat: true }); }
      await cdp('Input.dispatchKeyEvent', { ...enter, type: 'keyUp', text: undefined });
      assert.equal((await boxes()).length, 4);
    });

    await t.test('hoja: lo que no se ve se dice, y un texto que parece fórmula no se ejecuta', async () => {
      await open('spreadsheet', '');
      await type('#sheet-proposal', 'Concepto,Coste,Total\nServi\u200bcio,10,"=HYPERLINK(""https://ejemplo.invalid"",""ver"")"');
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 2, 'dos celdas');
      assert.match(await text('[data-change="1"]'), /⟦U\+200B⟧.*Trae un carácter que no se ve/);
      assert.match(await text('[data-change="2"]'), /=HYPERLINK\(.*su resultado no se calcula aquí.*algo de fuera/);
      assert.equal(await run(`return document.querySelectorAll('.grid-wrap a, .grid-wrap iframe, .grid-wrap img').length`), 0);
      await shoot('hoja-oculto');
    });

    await t.test('hoja de 5.000 filas: solo se pinta lo que se ve y F8 llega a cualquier sitio', async () => {
      await open('spreadsheet', 'filas=5000');
      const painted = () => run<number>(`return document.querySelectorAll('.grid-wrap tbody input').length`);
      assert.ok(await painted() < 500, `${await painted()} campos`);
      await run(`document.querySelector('#sheet-proposal').value = [...Array(5000)].map((_, i) => i ? 'P-' + i + ',Cliente ' + ((i - 1) % 40) + ',' + ((i - 1) % 9 + 1) + ',' + (i % 100 === 50 ? 999 : (i - 1) % 50 + 5) + ',=C' + (i + 1) + '*D' + (i + 1) : 'Pedido,Cliente,Unidades,Precio,Total').filter((_, i) => i !== 4000).join('\\n');
        document.querySelector('#sheet-proposal').dispatchEvent(new Event('input', { bubbles: true }))`);
      const took = await run<number>(`const start = performance.now(); [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Revisar propuesta').click(); return performance.now() - start`);
      await until(async () => (await text('.proposal-bar .count')).startsWith('1 de '), 'propuesta');
      const inView = () => run(`const box = document.activeElement.getBoundingClientRect(); const grid = document.querySelector('.grid-wrap').getBoundingClientRect(); return document.activeElement.matches('[data-change]') && box.top >= grid.top && box.bottom <= grid.bottom + 1`);
      for (let i = 0; i < 3; i += 1) { await press(F8); await until(inView, 'cambio a la vista'); }
      await press(SHIFT, F8); await press(SHIFT, F8); await press(SHIFT, F8); await press(SHIFT, F8);
      await until(inView, 'el último cambio, a la vista');
      assert.ok(await painted() < 700, 'sigue pintando solo lo que se ve');
      // Escribir, bajar con Intro y desplazarse: lo que se tarda en cada paso.
      const typing = await run<number>(`document.querySelector('.grid-wrap').scrollTop = 0; const e = document.getElementById('cell-1-1') ?? document.querySelector('.grid-wrap tbody input'); e.focus();
        const times = []; for (let i = 0; i < 20; i++) { const start = performance.now(); e.value = 'Cliente ' + i; e.dispatchEvent(new Event('input', { bubbles: true })); document.body.offsetHeight; times.push(performance.now() - start); } return times.sort((a, b) => a - b)[10]`);
      const scrolling = await command('POST', '/execute/async', { script: `const done = arguments[0]; const grid = document.querySelector('.grid-wrap'); const times = []; let last = performance.now(); let n = 0;
        const step = (now) => { times.push(now - last); last = now; grid.scrollTop += 900; if (++n < 60) requestAnimationFrame(step); else done(times.slice(2).sort((a, b) => a - b)[Math.floor(times.length * 0.9)]); }; requestAnimationFrame(step);`, args: [] }) as number;
      t.diagnostic(`5.000 filas: comparar ${Math.round(took)} ms, una tecla ${typing.toFixed(1)} ms, fotograma al desplazar (p90) ${scrolling.toFixed(1)} ms`);
      assert.ok(typing < 100 && took < 3000 && scrolling < 120, 'sin tirones');
      await shoot('hoja-5000');
    });

    await t.test('hoja: los avisos no se esconden bajo una fórmula larga, ni al aceptarlos todos', async () => {
      const long = `=${'B2+'.repeat(260)}WEBSERVICE("https://ejemplo.invalid")`;
      await open('spreadsheet', '', 480, 700);
      await send();
      await answer(`Concepto,Coste,Total\nNueva,1,\nServicio,"${long.replaceAll('"', '""')}",=B2*2`);
      assert.deepEqual((await boxes()).map((name) => name.split(': ')[1]), ['fila nueva tras la 1', 'B2']);
      await press(F8);
      await settled();
      const notes = await run<{ text: string; seen: boolean }[]>(`const box = document.querySelector('[data-change="2"]'); const inside = (el, area) => { const [a, b] = [el.getBoundingClientRect(), area.getBoundingClientRect()]; return a.height > 0 && a.top >= b.top - 1 && a.bottom <= b.bottom + 1; };
        return [...box.querySelectorAll('.note')].map((note) => ({ text: note.textContent, seen: inside(note, box) && !note.closest('.text') && inside(note, document.querySelector('.grid-wrap')) }))`);
      assert.deepEqual(notes.map((note) => note.seen), [true, true], JSON.stringify(notes));
      assert.match(notes.map((note) => note.text).join(), /Pasa a ser una fórmula.*algo de fuera/);
      await shoot('hoja-formula-larga-480');
      await click('Aceptar todo');
      await until(() => run(`return document.querySelectorAll('.confirm li').length === 2`), 'lista');
      const list = await run<string[]>(`return [...document.querySelectorAll('.confirm li')].map((li) => li.textContent.replace(/\\s+/g, ' ').trim())`);
      assert.match(list.join('\n'), /fila nueva tras la 1.*La fórmula de C2 mira a filas que se mueven/, 'dice qué fórmula se queda atrás');
      assert.match(list.find((item) => item.startsWith('B2'))!, /^B2 Pasa a ser una fórmula\..*algo de fuera.*B2\+B2/, 'el aviso va antes que el texto largo');
    });

    await t.test('hoja: al cerrar y reabrir se recuerda lo enviado, y lo escrito después no se pisa', async () => {
      await open('spreadsheet', SHEET);
      await send();
      await click('Cerrar revisión');
      await click('Volver a abrir');
      await until(() => cell('1-2'), 'reabierta');
      await type('#cell-1-2', '777');
      await type('#sheet-proposal', PROPOSAL);
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 6, 'propuesta');
      assert.match((await boxes())[0], /C2, en conflicto/);
      await click('Aceptar todo');
      await breathe();
      await click('Sí, aceptar 5 cambios');
      await until(async () => (await boxes()).length === 1, 'aplicados');
      assert.equal(await cell('1-2'), '777');
      const kept = () => run<string[]>(`return Object.keys(localStorage).filter((name) => name.endsWith(':enviado'))`);
      assert.equal((await kept()).length, 1);
      await breathe();
      await click('Descartar la propuesta: C2');
      await until(async () => (await kept()).length === 0, 'al terminar se borra');
      // Recargar y traer la respuesta del chat también sirve: se sabe cuál se esperaba.
      await open('spreadsheet', SHEET);
      await send();
      await open('spreadsheet', SHEET, 1180, 900, true);
      assert.equal(await run(`return [...document.querySelectorAll('button')].find((b) => b.textContent.includes('Traer respuesta')).disabled`), false);
    });

    await t.test('sin saber qué leyó el bot se dice, y no se ofrece aceptarlos todos', async () => {
      await open('spreadsheet', SHEET);
      await type('#cell-1-2', '777');
      await type('#sheet-proposal', PROPOSAL);
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 6, 'propuesta');
      assert.match(await text('.proposal-bar'), /No se sabe qué versión de la hoja leyó el bot/);
      assert.equal(await run(`return document.querySelectorAll('[data-all="yes"]').length`), 0);
      assert.equal(await run(`return document.querySelectorAll('[data-all="no"]').length`), 1);
      await shoot('hoja-sin-saber');
      await click('Aceptar: C2');
      await until(async () => await cell('1-2') === '14', 'de uno en uno, sí');
    });

    await t.test('hoja: una respuesta ya revisada no pasa por la del envío siguiente', async () => {
      const pasted = () => run<string>(`return document.querySelector('#sheet-proposal').value`);
      const kept = () => run<number>(`return Object.keys(localStorage).filter((name) => name.endsWith(':enviado')).length`);
      const AGAIN = 'Concepto,Coste,Total\nServicio,12,=B2*2';
      await open('spreadsheet', '');
      await send();
      await type('#sheet-proposal', AGAIN);
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 1, 'propuesta');
      await click('Aceptar: B2');
      await until(async () => (await boxes()).length === 0 && await pasted() === '', 'casilla vacía al terminar');
      await type('#cell-1-1', '777');
      await type('#sheet-proposal', AGAIN);
      await type('#cell-1-1', '778');
      assert.equal(await pasted(), AGAIN, 'editar una celda conserva una propuesta pegada que aún no se ha revisado');
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 1, 'propuesta pegada tras resolver una anterior');
      await click('Rechazar: B2');
      await until(async () => (await boxes()).length === 0, 'rechazo de la segunda propuesta');
      await type('#cell-1-1', '777');
      await type('#sheet-proposal', AGAIN);
      await click('Enviar cambios al chat');
      await until(async () => await run('return window.__spreadsheetDraftTest.calls.length') === 2 && await pasted() === '', 'casilla vacía al enviar');
      await type('#sheet-proposal', AGAIN);
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 1, 'la misma respuesta');
      assert.match(await text('.proposal-bar'), /No se sabe qué versión de la hoja leyó el bot/);
      assert.equal(await run(`return document.querySelectorAll('[data-all="yes"]').length`), 0);
      assert.equal(await cell('1-1'), '777');
      // Resolverlo a mano también es terminar.
      assert.equal(await kept(), 1);
      await type('#cell-1-1', '12');
      await until(async () => (await boxes()).length === 0 && await kept() === 0, 'resuelto a mano');
    });

    await t.test('casi 25.000 cambios: la lista de «Aceptar todo» sale sin esperar', async () => {
      await open('spreadsheet', 'filas=5000');
      await send();
      await run(`window.__spreadsheetDraftTest.reply('\`\`\`csv\\nPedido,Cliente,Unidades,Precio,Total\\n' + [...Array(4999)].map((_, i) => ['Q' + i, 'Otro ' + i, i + 100, i + 200, '=C' + (i + 2) + '+D' + (i + 2)].join(',')).join('\\n') + '\\n\`\`\`')`);
      await click('Traer respuesta del bot');
      await until(async () => (await text('.proposal-bar .count')) === '1 de 24995', 'propuesta');
      const spent = await command('POST', '/execute/async', { script: `const done = arguments[0]; const start = performance.now(); document.querySelector('[data-all="yes"]').click();
        const wait = () => (document.querySelector('.confirm') ? done(performance.now() - start) : setTimeout(wait, 5)); wait();`, args: [] }) as number;
      t.diagnostic(`24.995 cambios: ${Math.round(spent)} ms hasta ver la lista`);
      assert.ok(spent < 700, `${Math.round(spent)} ms`);
    });

    await t.test('un borrador de main se abre intacto y no se reescribe por mirar una propuesta', async () => {
      await open('spreadsheet', 'version=3');
      const key = 'omabot.spreadsheet-draft.v1:canal-hoja-fake:hoja-prueba';
      const old = JSON.stringify({ source: 'Concepto,Coste,Total\nServicio,10,=B2*2', delimiter: ',', rows: [['Concepto', 'Coste', 'Total'], ['Servicio', '15', '=B2*2']], comments: [{ id: 1, range: 'B2', quote: 'B2', note: 'Mirar' }], nextId: 2,
        revisions: [{ id: 1, rows: [['Concepto', 'Coste', 'Total'], ['Servicio', '10', '=B2*2']], label: 'Antes de editar B2' }], nextRevisionId: 2 });
      await run('localStorage.setItem(arguments[0], arguments[1])', key, old);
      await open('spreadsheet', 'version=3', 1180, 900, true);
      assert.equal(await cell('1-1'), '15');
      assert.match(await text('.notes'), /B2: Mirar/);
      await type('#sheet-proposal', 'Concepto,Coste,Total\nServicio,18,=B2*2');
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 1, 'propuesta');
      assert.equal(await run('return localStorage.getItem(arguments[0])', key), old);
      await click('Aceptar: B2');
      await until(async () => await cell('1-1') === '18', 'aceptado');
      assert.deepEqual(Object.keys(JSON.parse(await run('return localStorage.getItem(arguments[0])', key))).filter((name) => !(name in JSON.parse(old))).filter((name) => !['saved', 'pageVersion'].includes(name)), [], 'sin campos nuevos');
    });

    await t.test('hoja: las pieles, el tema claro y 480 px', async () => {
      for (const [skin, width] of [['grafito', 1180], ['calido', 1180], ['claro', 1180], ['noche', 480], ['claro', 480]] as const) {
        await open('spreadsheet', `${SHEET}&skin=${skin}`, width);
        await type('#sheet-proposal', PROPOSAL);
        await click('Revisar propuesta');
        await until(async () => (await boxes()).length === 6, skin);
        await fits(`${skin} ${width}`);
        await press(F8);
        await shoot(`hoja-${skin}-${width}`);
      }
    });

    const KEY = 'omabot.presentation-draft.canal-presentacion-fake';
    /** Lo enviado, con unos cuantos cambios del bot. */
    const REVISED = `const sent = JSON.parse(window.__presentationDraftTest.calls[0].text); const { slides } = sent;
      slides[0].title = 'Resultados del trimestre'; slides[1].elements[0].text = 'CTR: 4,2 % · Conversión por clic: 11 %'; slides[1].elements.push({ id: 'cost', text: 'Coste por clic: 2 EUR' });
      slides[1].notes = slides[1].notes.replace('Hipótesis: todas', 'Supuesto: casi todas'); slides[2].elements.pop(); slides.splice(3, 1);
      slides.push({ id: 'siguiente', title: 'Siguientes pasos', elements: [{ id: 'a', text: 'Repetir la prueba en enero' }], notes: '' });
      window.__presentationDraftTest.reply('Aquí va:\\n\`\`\`json\\n' + JSON.stringify({ slides }) + '\\n\`\`\`');`;
    const reviewSlides = async (query = '', width = 1180) => {
      await open('presentation', query, width);
      await click('Enviar revisión al chat');
      await until(() => run(`return window.__presentationDraftTest.calls.length === 1`), 'enviada');
      await run(REVISED);
    };
    const field = (slide: number, label: number) => `article:nth-of-type(${slide}) .fields label:nth-of-type(${label}) :is(input, textarea)`;
    const value = (selector: string) => run<string>(`return document.querySelector(arguments[0]).value`, selector);

    await t.test('presentación: el cambio se ve sobre la diapositiva y la tira dice cuáles cambian', async () => {
      await reviewSlides();
      await click('Traer respuesta del bot');
      await until(async () => (await boxes()).length === 7, 'propuesta');
      assert.deepEqual(await boxes(), ['Diapositiva 1, título', 'Diapositiva 2, alcance', 'Diapositiva 2, punto nuevo', 'Diapositiva 2, notas', 'Diapositiva 3, punto que se quita', 'Diapositiva 4 entera', 'Diapositiva nueva'].map((name, i) => `Cambio ${i + 1} de 7: ${name}`));
      assert.equal(await focused(), 'Cambio 1 de 7: Diapositiva 1, título');
      const seen = () => run(`const box = document.activeElement.getBoundingClientRect(); return box.top >= document.querySelector('.stuck').getBoundingClientRect().bottom && box.bottom <= innerHeight`);
      await settled();
      assert.equal(await seen(), true, 'el primer cambio queda a la vista, sin que lo tape la barra');
      assert.deepEqual(await run(`return [...document.querySelectorAll('.strip button')].map((b) => b.getAttribute('aria-label'))`), ['Diapositiva 1: Objetivo, 1 cambio por decidir', 'Diapositiva 2: Resultados, 3 cambios por decidir', 'Diapositiva 3: Explicación, 1 cambio por decidir',
        'Diapositiva 4: Propuestas, 1 cambio por decidir', 'Diapositiva 5: Decisión solicitada', 'Diapositiva nueva: Siguientes pasos, 1 cambio por decidir']);
      assert.equal(await value(field(1, 1)), 'Objetivo', 'nada se aplica al llegar');
      await shoot('presentacion-noche');
      await press(F8);
      await shoot('presentacion-puntos');
      assert.equal(await seen(), true, 'y el siguiente también');
      await press(TAB);
      await press(ENTER);
      await until(async () => await value(field(2, 2)) === 'CTR: 4,2 % · Conversión por clic: 11 %', 'punto aceptado');
      assert.equal(await focused(), 'Cambio 2 de 6: Diapositiva 2, punto nuevo');
      await click('Deshacer');
      await until(async () => (await value(field(2, 2))).startsWith('CTR: 4 %'), 'deshecho');
      assert.equal((await boxes()).length, 7);
      await breathe();
      await click('Aceptar todo');
      await breathe();
      await until(() => run(`return document.querySelectorAll('.confirm li').length === 7`), 'confirmación');
      await shoot('presentacion-aceptar-todo');
      await press(ESCAPE);
      await run(`document.querySelector('.strip').scrollIntoView({ block: 'start' }); document.querySelector('.strip').closest('div').scrollTop -= 110`);
      await shoot('presentacion-tira');
      await breathe();
      await click('Aceptar todo');
      await breathe();
      await click('Sí, aceptar 7 cambios');
      await until(() => run(`return document.querySelectorAll('article').length === 5 && !document.querySelector('[data-change]')`), 'todo aplicado');
      const saved = JSON.parse(await run('return localStorage.getItem(arguments[0])', KEY));
      assert.deepEqual(saved.slides.map((slide: { title: string }) => slide.title), ['Resultados del trimestre', 'Resultados', 'Explicación', 'Decisión solicitada', 'Siguientes pasos']);
      assert.deepEqual(Object.keys(saved).filter((name) => name !== 'saved'), ['slides', 'comments', 'chart'], 'lo guardado no cambia de forma');
      assert.equal(await run('return window.__presentationDraftTest.calls.length'), 1, 'decidir no envía nada');
    });

    await t.test('presentación: conflicto, doble pulsación y borrador de main', async () => {
      await reviewSlides();
      await type(field(1, 1), 'Mi título');
      await click('Traer respuesta del bot');
      await until(async () => (await boxes()).length === 7, 'propuesta');
      assert.match((await boxes())[0], /título, en conflicto/);
      await shoot('presentacion-conflicto');
      await run(`const all = () => [...document.querySelectorAll('[data-proposal-action]')]; const [a] = all();
        const fire = (el, detail) => el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail, clientX: 300, clientY: 300 }));
        fire(a, 1); setTimeout(() => fire(all()[0], 2), 30);`);
      await wait(200);
      assert.equal((await boxes()).length, 6, 'el doble clic decide uno');
      await breathe();
      await click('Aceptar todo');
      await breathe();
      await click('Sí, aceptar 5 cambios');
      await until(async () => (await boxes()).length === 1, 'queda el conflicto');
      assert.equal(await value(field(1, 1)), 'Mi título');
      const old = await run<string>(`const draft = JSON.parse(localStorage.getItem(arguments[0])); draft.slides[0].title = 'De antes'; const raw = JSON.stringify(draft); localStorage.clear(); localStorage.setItem(arguments[0], raw); return raw`, KEY);
      await run(`window.addEventListener('beforeunload', (event) => event.stopImmediatePropagation(), true)`);
      await command('POST', '/url', { url: 'about:blank' });
      await open('presentation', '', 1180, 900, true);
      if (await run('return localStorage.getItem(arguments[0])', KEY) !== old) {
        // La vista anterior guardó lo suyo al salir: se repite con ella ya cerrada.
        await run(`localStorage.clear(); localStorage.setItem(arguments[0], arguments[1])`, KEY, old);
        await open('presentation', '', 1180, 900, true);
      }
      assert.equal(await value(field(1, 1)), 'De antes');
      assert.equal(await run('return localStorage.getItem(arguments[0])', KEY), old);
    });

    await t.test('presentación: también recuerda lo enviado y dice cuándo no se sabe', async () => {
      const answerText = () => run<string>(`let text; const { reply } = window.__presentationDraftTest; window.__presentationDraftTest.reply = (value) => { text = value; }; ${REVISED} window.__presentationDraftTest.reply = reply; return text`);
      await open('presentation');
      await click('Enviar revisión al chat');
      await until(() => run(`return window.__presentationDraftTest.calls.length === 1`), 'enviada');
      const body = await answerText();
      await click('Cerrar');
      await click('Volver a abrir');
      await until(() => run(`return document.querySelector('article')`), 'reabierta');
      await type(field(1, 1), 'Escrito después');
      await type('#slides-proposal', body);
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 7, 'propuesta');
      assert.match((await boxes())[0], /título, en conflicto/);
      await click('Rechazar todo');
      await breathe();
      await click('Sí, rechazar 7 cambios');
      const empty = () => run(`return document.querySelector('#slides-proposal').value === '' && !document.querySelector('[data-change]')`);
      await until(empty, 'casilla vacía al terminar');
      await type(field(1, 1), 'Otra vez');
      await click('Enviar revisión al chat');
      await until(() => run(`return window.__presentationDraftTest.calls.length === 2`), 'segundo envío');
      await type('#slides-proposal', body);
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length > 0, 'la misma respuesta');
      assert.match(await text('.proposal-bar'), /No se sabe qué versión de la presentación leyó el bot/);
      assert.equal(await run(`return document.querySelectorAll('[data-all="yes"]').length`), 0);
      await open('presentation');
      await type('#slides-proposal', body);
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 7, 'propuesta sin envío');
      assert.match(await text('.proposal-bar'), /No se sabe qué versión de la presentación leyó el bot/);
      assert.equal(await run(`return document.querySelectorAll('[data-all="yes"]').length`), 0);
    });

    await t.test('presentación: las pieles, el tema claro, 480 px y movimiento reducido', async () => {
      for (const [skin, width] of [['grafito', 1180], ['calido', 1180], ['claro', 1180], ['noche', 480], ['claro', 480]] as const) {
        await reviewSlides(`skin=${skin}`, width);
        await click('Traer respuesta del bot');
        await until(async () => (await boxes()).length === 7, skin);
        await fits(`${skin} ${width}`);
        const cut = await run(`return [...document.querySelectorAll('.preview')].some((el) => el.scrollHeight > el.clientHeight + 1)`);
        assert.equal(cut, false, 'ningún cambio queda cortado');
        await press(F8);
        await shoot(`presentacion-${skin}-${width}`);
      }
      await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
      await open('spreadsheet', SHEET);
      await type('#sheet-proposal', PROPOSAL);
      await click('Revisar propuesta');
      await until(async () => (await boxes()).length === 6, 'propuesta');
      await click('Aceptar: C2');
      await until(async () => await cell('1-2') === '14', 'aceptado');
      assert.equal(await run(`return document.getAnimations().filter((a) => a.playState === 'running' && a.effect.getComputedTiming().duration > 0).length`), 0);
      await cdp('Emulation.setEmulatedMedia', { features: [] });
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
