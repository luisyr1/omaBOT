// Conectar Google y ver la agenda (#1654) con «Complementos» de verdad, un puente falso y datos inventados.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const SHOTS = process.env.OMABOT_SHOTS;
const [ENTER, ESCAPE, TAB, SPACE, DOWN] = ['', '', '', ' ', ''];

test('Google: conectar paso a paso y ver la agenda de hoy', { timeout: 170_000 }, async (t) => {
  if (['chromedriver', 'chromium'].some((name) => spawnSync(name, ['--version'], { stdio: 'ignore' }).status !== 0)) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  let base = '';
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') { t.skip('El entorno bloquea el puerto local que necesita la prueba'); return; }
      throw error;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    const driverPort = await freePort();
    base = `http://127.0.0.1:${driverPort}`;
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`${base}${route}`, { method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } });
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:loggingPrefs': { browser: 'ALL' }, 'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1100,900'] } } } })).sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const cdp = (cmd: string, params: unknown) => command('POST', '/goog/cdp/execute', { cmd, params });
    const run = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const press = (...keys: string[]) => command('POST', '/actions', { actions: [{ type: 'key', id: 'k', actions: keys.flatMap((value) => [{ type: 'keyDown', value }, { type: 'keyUp', value }]) }] });
    const open = async (query = '') => {
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/google.html${query}` });
      await until(() => run(`return !!window.__google && !!document.querySelector('.google')`));
    };
    const text = (): Promise<string> => run(`return document.querySelector('.google').innerText`);
    const says = (words: string) => until(() => run(`return document.querySelector('.google').innerText.includes(${JSON.stringify(words)})`), words);
    const focused = (selector: string) => until(() => run(`return document.activeElement?.matches(${JSON.stringify(selector)})`), selector);
    const click = (label: string) => until(() => run(`const b = [...document.querySelectorAll('.google button')].find((b) => b.textContent.trim() === ${JSON.stringify(label)} && !b.disabled); b?.click(); return !!b`), label);
    const type = (selector: string, value: string) => run(`const e = document.querySelector('${selector}'); e.value = ${JSON.stringify(value)}; e.dispatchEvent(new Event('input', { bubbles: true }))`);
    const calls = (): Promise<any[]> => run(`return window.__google.calls`);
    const opened = (): Promise<string[]> => run(`return window.__google.opened`);
    const clickAny = (label: string, selector = 'button') => until(() => run(`const b = [...document.querySelectorAll(${JSON.stringify(selector)})].find((b) => b.textContent.trim() === ${JSON.stringify(label)} && !b.disabled); b?.click(); return !!b`), label);
    const shot = async (name: string) => {
      if (!SHOTS) return;
      mkdirSync(SHOTS, { recursive: true });
      await run(`return document.fonts.ready.then(() => Promise.all(document.getAnimations().filter((a) => a.effect.getTiming().iterations !== Infinity).map((a) => a.finished.catch(() => {})))).then(() => new Promise((r) => setTimeout(() => r(true), 400)))`);
      writeFileSync(`${SHOTS}/${name}.png`, Buffer.from(await command('GET', '/screenshot'), 'base64'));
    };
    const ID = '482100-prueba.apps.googleusercontent.com';
    const SECRET = 'GOCSPX-testigo-secreto';
    const toPaste = async () => { await click('Conectar Google'); await click('Entendido, seguir'); await click('Ya estoy dentro'); await click('Ya sé cuál es'); await click('Ya veo los dos textos'); };
    const toWaiting = async () => { await toPaste(); await type('[data-id]', ID); await type('[data-secret]', SECRET); await click('Seguir'); await click('Ya está encendido'); await click('Continuar en el navegador'); await says('Te esperamos en el navegador'); };
    const yes = async () => { await says('¿Es la tuya?'); await click('Sí, es la mía'); };

    await t.test('recorrido entero solo con teclado', async () => {
      await open();
      await says('Conectar Google');
      await shot('01-sin-conectar');
      await run(`document.querySelector('[data-start]').focus()`);
      await press(ENTER);
      await focused('[data-title]');
      await says('Paso 1 de 7');
      await says('Quedan 6 más');
      assert.match(await text(), /No podrá crear, cambiar ni borrar nada[^]*Ningún bot ni ninguna IA la recibe/);
      await shot('02-antes');
      await press(TAB, ENTER);
      await says('Paso 2 de 7');
      await focused('[data-title]');
      await press(TAB, ENTER);
      assert.deepEqual(await opened(), ['https://console.cloud.google.com/auth/overview/personal?clientType=desktop']);
      await shot('03-abrir');
      await press(TAB, TAB, ENTER);
      await says('Paso 3 de 7');
      await says('personal-mode-app');
      await focused('[data-title]');
      await shot('04-proyecto');
      await press(TAB, ENTER);
      await says('Aplicación de escritorio');
      await focused('[data-title]');
      assert.match(await text(), /cliente de OAuth[^]*sin marcar «Usar este cliente para un agente con IA»/);
      const button = await run(`return [...document.querySelectorAll('.google button')].find((b) => b.textContent === 'Ya veo los dos textos').getBoundingClientRect().bottom <= innerHeight - 24`);
      assert.equal(button, true, 'el botón cabe entero en una ventana de portátil');
      await shot('05-llave');
      await press(TAB, TAB, ENTER);
      await says('Paso 5 de 7');
      await focused('[data-title]');
      await press(TAB, ENTER);
      await says('Pega aquí el ID de cliente.');
      await focused('[data-id]');
      assert.equal(await run(`return document.querySelector('[data-id]').getAttribute('aria-invalid')`), 'true');
      await press(...ID, TAB, ...SECRET);
      await shot('06-copiar');
      await press(ENTER);
      await says('Paso 6 de 7');
      await says('El número del tuyo es 482100.');
      await focused('[data-title]');
      await shot('07-encender');
      await press(TAB, ENTER);
      assert.equal((await opened()).at(-1), 'https://console.cloud.google.com/flows/enableapi?apiid=calendar-json.googleapis.com');
      await press(TAB, TAB, TAB, ENTER);
      await says('Paso 7 de 7');
      await says('Es el último');
      await focused('[data-title]');
      assert.equal((await calls()).some((c) => c.type === 'google_connect'), false, 'no se pide nada hasta decirlo');
      await shot('08-permiso');
      await press(TAB, ENTER);
      await says('Te esperamos en el navegador');
      await focused('[data-title]');
      await says('Quedan 5 minutos.');
      assert.equal((await opened()).at(-1), 'https://google.ejemplo.test/permiso?state=x');
      assert.deepEqual((await calls()).find((c) => c.type === 'google_connect').key, { client_id: ID, client_secret: SECRET });
      await shot('09-esperando');
      await run(`window.__google.finish()`);
      await says('Has conectado vega@ejemplo.test. ¿Es la tuya?');
      await focused('[data-title]');
      assert.doesNotMatch(await text(), /Repaso con Vega/, 'primero se dice de quién es');
      await says('Falta confirmar');
      assert.equal((await calls()).some((c) => c.type === 'google_agenda'), false, 'ni se pide la agenda');
      await shot('10-es-la-tuya');
      await press(TAB, ENTER);
      await says('Tu agenda de hoy');
      await focused('[data-title]');
      await says('Repaso con Vega');
      assert.match(await text(), /martes, 22 de diciembre/i);
      await says('Conectada');
      await says('vega@ejemplo.test');
      await shot('11-agenda');
      assert.doesNotMatch(await run(`return document.documentElement.innerHTML + JSON.stringify([{ ...localStorage }, { ...sessionStorage }, location.href])`), /testigo/, 'el secreto no queda en la página');
    });

    await t.test('la agenda dice qué pasa ahora, lo que cruza el día y lo que no', async () => {
      await open('?on');
      await says('Tren nocturno');
      const rows = await run(`return [...document.querySelectorAll('.agenda li')].map((li) => li.innerText.replace(/\\s+/g, ' ').trim())`);
      assert.match(rows[0], /^Todo el día Festivo inventado/);
      assert.match(rows[1], /^08:30 – 09:00 Llevar el paquete Oficina de ejemplo.*Ya ha pasado$/);
      assert.match(rows[2], /^10:00 – 10:45 Repaso con Vega.*con 2 personas más.*Trabajo Ahora$/);
      assert.match(rows[3], /Comida.*Siguiente$/);
      assert.match(rows[4], /Dijiste que no/);
      assert.match(rows[5], /^23:30 · sigue mañana Tren nocturno/);
      await run(`window.__google.events([])`);
      await click('Actualizar');
      await says('Hoy no tienes nada.');
      await shot('12-sin-nada');
      await run(`window.__google.script('google_agenda', { state: 'agenda', agenda: { day: '2026-12-22', events: [], truncated: false, unread: 2 } })`);
      await click('Actualizar');
      await says('No hay nada en los calendarios que se han podido leer.');
      await says('Hay 2 calendarios que no se han podido leer.');
      // El catálogo de abajo lo cuenta igual, y ningún agente aparece con acceso.
      assert.equal(await run(`const li = document.querySelector('[data-complement="google-calendar"]'); li.querySelector('summary').click(); return new Promise((r) => setTimeout(() => r(/Configurado/.test(li.innerText) && /Ningún agente puede verla ni usarla/.test(li.innerText)), 100))`), true);
    });

    await t.test('ir a otra pantalla y volver no pierde el paso ni lo copiado', async () => {
      await open();
      await toPaste();
      await type('[data-id]', ID);
      await type('[data-secret]', SECRET);
      await run(`window.__google.leave(); window.__google.enter()`);
      await says('Paso 5 de 7');
      assert.deepEqual(await run(`return [document.querySelector('[data-id]').value, document.querySelector('[data-secret]').value]`), [ID, SECRET]);
      await click('Seguir');
      await click('Ya está encendido');
      await click('Continuar en el navegador');
      await says('Te esperamos');
      await run(`window.__google.leave(); window.__google.enter()`);
      await says('Te esperamos en el navegador');
      await run(`window.__google.leave(); window.__google.finish(); window.__google.enter()`);
      await says('¿Es la tuya?');
      await run(`window.__google.leave(); window.__google.enter()`);
      await yes();
      await says('Repaso con Vega');
      // Dejarlo sí lo olvida.
      await open();
      await toPaste();
      await type('[data-id]', ID);
      await click('Atrás'); await click('Atrás'); await click('Atrás'); await click('Atrás');
      await click('Ahora no');
      await focused('[data-start]');
      await toPaste();
      assert.equal(await run(`return document.querySelector('[data-id]').value`), '');
    });

    await t.test('cancelar vuelve al paso con la llave puesta', async () => {
      await open();
      await toWaiting();
      await click('Cancelar');
      await says('Paso 7 de 7');
      assert.equal((await calls()).at(-1).type, 'google_cancel');
      await click('Continuar en el navegador');
      await says('Te esperamos');
      assert.equal((await calls()).filter((c) => c.type === 'google_connect').length, 2);
      // Si el navegador no se abre, se dice y se puede copiar la dirección.
      await run(`window.__google.breakOpen(true)`);
      await click('Abrir otra vez');
      await says('No se ha podido abrir el navegador.');
      await shot('13-navegador-cerrado');
    });

    await t.test('desde el paquete se conserva el borrador y la cuenta con filtros activos', async () => {
      await open('?host=linux&on&reconnect&account=ana@ficticia.test');
      const pack = '[data-pack="morning"]';
      await says('ana@ficticia.test');
      await run(`const input = document.querySelector('.finder input[type=search]'); input.value = 'plazo'; input.dispatchEvent(new Event('input', { bubbles: true })); const availability = document.querySelectorAll('.finder select')[1]; availability.value = 'pending'; availability.dispatchEvent(new Event('change', { bubbles: true }))`);
      await clickAny('Ver qué se instalaría', `${pack} button`);
      await until(() => run(`return !!document.querySelector('${pack} [data-review]')`));
      await clickAny('Google Calendar', `${pack} .related button`);
      await until(() => run(`return !!document.querySelector('[data-complement="google-calendar"]')`));
      assert.equal(await run(`return document.querySelector('.finder [role=status]').textContent.includes('filtros se conservan')`), true, 'la ficha filtrada no explica que mantiene los filtros');
      await clickAny('Ir a la configuración de Google Calendar', '[data-complement="google-calendar"] button');
      await run(`window.__google.script('google_connect', { state: 'failed', problem: 'invalid_key' })`);
      await click('Volver a conectar');
      await until(() => run(`return !!document.querySelector('[data-id]')`));
      await clickAny('Outlook', `${pack} .related button`);
      await until(() => run(`return !!document.querySelector('[data-complement="outlook"] details[open]')`));
      await run(`document.querySelector('[data-complement="outlook"] summary').click()`);
      await until(() => run(`return !document.querySelector('[data-complement="outlook"] details[open]')`));
      await type('[data-id]', ID);
      await type('[data-secret]', SECRET);
      await click('Seguir');
      await click('Ya está encendido');
      await click('Continuar en el navegador');
      await says('Te esperamos en el navegador');
      await run(`window.__google.finish('cancelled')`);
      await says('Has cancelado en Google');
      await focused(`${pack} h3`);
      assert.equal(await run(`return !!document.querySelector('${pack} [data-review]')`), true, 'se pierde la vista previa del paquete');
      assert.match(await run(`return document.querySelector('${pack} [data-review]').innerText`), /Correo y agenda/, 'cambia el contenido de la vista previa');
      assert.deepEqual(await run(`return [document.querySelector('.finder input[type=search]').value, document.querySelectorAll('.finder select')[1].value]`), ['plazo', 'pending'], 'se pierden filtros activos');
      assert.equal(await run(`return document.querySelector('.google').innerText.includes('ana@ficticia.test')`), true, 'se pierde la cuenta seleccionada');
      assert.equal(await run(`return document.activeElement?.textContent?.trim()`), 'Preparar mi mañana', 'el foco vuelve al paquete');
      assert.equal(await run(`return document.querySelector('${pack}').getBoundingClientRect().top < 120`), true, 'la posición del paquete no se recupera');
      const statusCount = await run(`return window.__google.calls.filter((c) => c.type === 'google_status').length`);
      await run(`window.dispatchEvent(new Event('focus'))`);
      await until(() => run(`return window.__google.calls.filter((c) => c.type === 'google_status').length > ${statusCount}`));
      assert.equal(await run(`return document.activeElement?.textContent?.trim()`), 'Preparar mi mañana', 'el refresco al volver roba el foco');
      assert.equal(await run(`return document.querySelector('${pack}').getBoundingClientRect().top < 120`), true, 'el refresco al volver mueve la posición del paquete');

      // Cambia la cuenta simulada y refresca el estado en la misma página antes de otro intento.
      await click('Dejarlo');
      await says('Google ha dejado de aceptar el permiso');
      await run(`window.__google.account({ account: 'leo@ficticio.test', needs_reconnect: true }); window.dispatchEvent(new Event('focus'))`);
      await says('leo@ficticio.test');
      assert.equal(await run(`return document.querySelector('.google').innerText.includes('leo@ficticio.test')`), true, 'no se refleja la cuenta previa al nuevo intento');
      await clickAny('Google Calendar', `${pack} .related button`);
      await clickAny('Ir a la configuración de Google Calendar', '[data-complement="google-calendar"] button');
      await run(`window.__google.script('google_connect', 'hold')`);
      await click('Volver a conectar');
      await until(() => run(`return window.__google.heldCount() === 1`));
      await run(`window.__google.script('google_wait', 'hold')`);
      await run(`window.dispatchEvent(new Event('focus'))`);
      await run(`window.__google.release({ state: 'waiting', auth_url: 'https://google.ejemplo.test/permiso?state=x', seconds_left: 290 })`);
      await says('Te esperamos en el navegador');
      await until(() => run(`return window.__google.heldCount() === 1`));
      await click('Cancelar');
      await focused(`${pack} h3`);
      assert.equal(await run(`return document.querySelector('.google').innerText.includes('leo@ficticio.test')`), true, 'no se conserva la segunda cuenta');
      await run(`window.__google.release({ state: 'failed', problem: 'cancelled' })`);
      await new Promise(resolve => setTimeout(resolve, 30));
      await focused(`${pack} h3`);
      assert.equal(await run(`return !!document.querySelector('${pack} [data-review]')`), true, 'la respuesta tardía cambia el borrador');
    });

    await t.test('una cancelación confirmada desde Ajustes no usa el contexto de otra ficha', async () => {
      await open('?host=linux&on&reconnect&account=cuenta-ficticia@ejemplo.test');
      const pack = '[data-pack="morning"]';
      await clickAny('Outlook', `${pack} .related button`);
      await until(() => run(`return !!document.querySelector('[data-complement="outlook"] details[open]')`));
      await run(`document.querySelector('[data-complement="outlook"] summary').click()`);
      await until(() => run(`return !document.querySelector('[data-complement="outlook"] details').open`));
      await run(`document.querySelector('[data-complement="google-calendar"] details summary').click()`);
      await until(() => run(`return document.querySelector('[data-complement="google-calendar"] details').open`));
      await clickAny('Ir a la configuración de Google Calendar', '[data-complement="google-calendar"] button');
      await click('Volver a conectar');
      await says('Te esperamos en el navegador');
      await click('Cancelar');
      await focused('[data-title]');
      assert.equal(await run(`return document.activeElement?.textContent?.trim()`), 'Google ha dejado de aceptar el permiso', 'la cancelación independiente debe mantener Google enfocado');
      assert.equal(await run(`return document.activeElement?.closest('${pack}') !== null`), false, 'una consulta previa devuelve el foco al paquete equivocado');
    });

    await t.test('un fallo al cancelar desde el paquete deja el diagnóstico enfocado', async () => {
      await open('?host=linux&on&reconnect&account=cuenta-ficticia@ejemplo.test');
      const pack = '[data-pack="morning"]';
      await clickAny('Google Calendar', `${pack} .related button`);
      await clickAny('Ir a la configuración de Google Calendar', '[data-complement="google-calendar"] button');
      await click('Volver a conectar');
      await says('Te esperamos en el navegador');
      await run(`window.__google.script('google_cancel', { state: 'failed', problem: 'offline' })`);
      await click('Cancelar');
      await says('No hay conexión con Google');
      await focused('[data-problem="offline"] [data-title]');
      assert.equal(await run(`return document.activeElement?.textContent?.trim()`), 'No hay conexión con Google', 'un error de cancelación desvía el foco');
      assert.equal(await run(`return document.activeElement?.closest('${pack}') !== null`), false, 'un fallo no debe tratarse como una cancelación confirmada');
    });

    await t.test('cada problema dice qué hacer y tiene salida', async () => {
      const cases: [string, string | undefined, RegExp, string, string][] = [
        ['cancelled', undefined, /Has cancelado en Google[^]*No se ha conectado nada/, 'Volver a intentarlo', 'Te esperamos'],
        ['timed_out', undefined, /No ha llegado el permiso[^]*No se ha guardado nada/, 'Volver a intentarlo', 'Te esperamos'],
        ['wrong_account', undefined, /es de otra cuenta[^]*con la que creaste la llave/, 'Volver a intentarlo', 'Te esperamos'],
        ['bad_key', undefined, /no reconoce esa llave[^]*dos textos enteros/, 'Revisar la llave', 'Paso 5 de 7'],
        ['scope_missing', undefined, /deja marcadas las casillas/, 'Volver a intentarlo', 'Te esperamos'],
        ['blocked', undefined, /Tu organización no permite/, 'Revisar la llave', 'Paso 5 de 7'],
        ['offline', undefined, /No hay conexión con Google/, 'Volver a intentarlo', 'Te esperamos'],
        ['rate_limited', undefined, /esperar un momento/, 'Volver a intentarlo', 'Te esperamos'],
        ['unavailable', undefined, /no ha contestado bien/, 'Volver a intentarlo', 'Te esperamos'],
        ['del_futuro', undefined, /no ha contestado bien/, 'Volver a intentarlo', 'Te esperamos'],
        ['local', undefined, /no ha podido terminar/, 'Volver a intentarlo', 'Te esperamos'],
        ['keyring', 'locked', /El llavero está bloqueado/, 'Volver a intentarlo', 'Te esperamos'],
      ];
      for (const [problem, keyring, expected, exit, after] of cases) {
        await open();
        await toWaiting();
        await run(`window.__google.finish(${JSON.stringify(problem)}, ${JSON.stringify(keyring)})`);
        await until(() => run(`return document.querySelector('[data-problem]')?.dataset.problem === ${JSON.stringify(problem)}`), problem);
        await focused('[data-title]');
        assert.match(await text(), expected, problem);
        assert.doesNotMatch(await text(), /daemon|undefined|null|\[object/);
        await shot(`estado-${problem}`);
        await click(exit);
        await says(after);
        if (after.startsWith('Paso 5')) assert.equal(await run(`return document.querySelector('[data-secret]').value`), SECRET, 'sin volver a copiarla');
      }
      await open();
      await toWaiting();
      await run(`window.__google.finish('wrong_account')`);
      await click('Crear otra llave');
      await says('Paso 2 de 7');
      // Al leer la agenda, la cuenta sigue conectada.
      await open('?on');
      await says('Repaso con Vega');
      await run(`window.__google.script('google_agenda', { state: 'failed', problem: 'api_disabled' })`);
      await click('Actualizar');
      await says('Falta encender el calendario en Google');
      await says('Tu cuenta sigue conectada.');
      await says('El número del tuyo es 482100.');
      await shot('estado-api_disabled');
      await click('Abrir la página de Google');
      assert.equal((await opened()).at(-1), 'https://console.cloud.google.com/flows/enableapi?apiid=calendar-json.googleapis.com');
      await click('Volver a intentarlo');
      await until(async () => !(await text()).includes('Falta encender'));
    });

    await t.test('cuando Google deja de aceptar el permiso, se vuelve a conectar sin copiar nada', async () => {
      await open('?on');
      await says('Repaso con Vega');
      await run(`window.__google.account({ needs_reconnect: true }); window.__google.script('google_agenda', { state: 'failed', problem: 'needs_reconnect' })`);
      await click('Actualizar');
      await says('Google ha dejado de aceptar el permiso');
      assert.doesNotMatch(await text(), /Repaso con Vega/);
      await shot('14-volver-a-conectar');
      await click('Volver a conectar');
      await says('Te esperamos');
      assert.equal((await calls()).find((c) => c.type === 'google_connect').key, undefined);
      await run(`window.__google.finish()`);
      await says('Repaso con Vega');
      await run(`window.__google.account({ needs_reconnect: true, needs_key: true }); window.__google.script('google_agenda', { state: 'failed', problem: 'needs_reconnect' })`);
      await click('Actualizar');
      await click('Crear otra llave');
      await says('Paso 2 de 7');
      await run(`window.__google.leave(); window.__google.enter()`);
      await says('Paso 2 de 7');
    });

    await t.test('si reconectar falla y se cambia de pantalla, se reintenta con la llave guardada', async () => {
      const broken = `window.__google.account({ needs_reconnect: true })`;
      await open('?on');
      await says('Repaso con Vega');
      await run(broken);
      await run(`window.__google.leave(); window.__google.enter()`);
      await click('Volver a conectar');
      await says('Te esperamos');
      await run(`window.__google.finish('timed_out')`);
      await says('No ha llegado el permiso');
      await run(`window.__google.leave(); window.__google.enter()`);
      await says('No ha llegado el permiso');
      await click('Volver a intentarlo');
      await says('Te esperamos');
      assert.deepEqual((await calls()).filter((c) => c.type === 'google_connect').map((c) => c.key), [undefined, undefined]);
      // Cancelarlo no pregunta de quién es ni la da por conectada.
      await click('Cancelar');
      await says('Google ha dejado de aceptar el permiso');
      // Si la llave guardada ya no vale, entonces sí se pide.
      await run(`window.__google.script('google_connect', { state: 'failed', problem: 'invalid_key' })`);
      await click('Volver a conectar');
      await says('Paso 5 de 7');
    });

    await t.test('la pregunta sigue al reabrir la aplicación, y sin contestarla no se pide la agenda', async () => {
      await open('?on&ask');
      await says('Has conectado vega@ejemplo.test. ¿Es la tuya?');
      const asked = async () => (await calls()).filter((c) => c.type === 'google_agenda').length;
      // Volver a la ventana al cabo de un rato tampoco la pide.
      await run(`const real = Date.now; Date.now = () => real() + 3600000; window.dispatchEvent(new Event('focus')); window.__google.leave(); window.__google.enter()`);
      await says('¿Es la tuya?');
      await run(`window.__google.connection('disconnected')`);
      await says('Sin conexión con omaBOT');
      await run(`window.__google.connection('connected')`);
      await says('¿Es la tuya?');
      assert.equal(await asked(), 0);
      assert.doesNotMatch(await text(), /Actualizar|Tu agenda de hoy/);
      await click('Sí, es la mía');
      await says('Repaso con Vega');
      assert.deepEqual((await calls()).filter((c) => c.type === 'google_confirm').map((c) => c.account), ['vega@ejemplo.test']);
      assert.equal(await asked(), 1);
    });

    await t.test('una cuenta que no es la suya se quita desde la pregunta', async () => {
      await open();
      await toWaiting();
      await run(`window.__google.finish()`);
      await says('¿Es la tuya?');
      await click('No, quitarla');
      await says('Cuenta desconectada.');
      assert.equal((await calls()).at(-1).type, 'google_disconnect');
      await says('Conectar Google');
    });

    await t.test('desconectar pide confirmación y dice si falta algo en Google', async () => {
      await open('?on');
      await says('Repaso con Vega');
      await run(`document.querySelector('[data-remove]').focus()`);
      await press(ENTER);
      await focused('[data-confirm]');
      await shot('15-desconectar');
      await press(ESCAPE);
      await focused('[data-remove]');
      await press(ENTER);
      await focused('[data-confirm]');
      await run(`window.__google.script('google_disconnect', { state: 'failed', problem: 'keyring', keyring: 'locked' })`);
      await press(ENTER);
      await says('El llavero está bloqueado');
      await click('Volver');
      await says('Repaso con Vega');
      await click('Desconectar');
      await run(`window.__google.script('google_disconnect', { state: 'removed', revoked: false })`);
      await run(`document.querySelector('[data-confirm]').click()`);
      await says('Cuenta desconectada de este ordenador.');
      await focused('[data-notice]');
      assert.doesNotMatch(await text(), /Repaso con Vega|vega@/);
      await click('Abrir mi cuenta de Google');
      assert.equal((await opened()).at(-1), 'https://myaccount.google.com/connections');
      await shot('16-falta-en-google');
    });

    await t.test('una agenda que llega tarde no se enseña tras salir ni tras desconectar', async () => {
      await open('?on');
      await says('Repaso con Vega');
      await run(`window.__google.script('google_agenda', 'hold')`);
      await click('Actualizar');
      await click('Desconectar');
      await run(`document.querySelector('[data-confirm]').click()`);
      await says('Cuenta desconectada.');
      await run(`const g = window.__google; g.release({ state: 'agenda', agenda: { day: '2026-12-22', events: [g.at('12:00', '13:00', { title: 'TARDE' })], truncated: false, unread: 0 } }); return new Promise((r) => setTimeout(() => r(true), 60))`);
      assert.doesNotMatch(await text(), /TARDE/);
      await says('Conectar Google');
    });

    await t.test('los textos ajenos son planos y no salen de la pantalla', async () => {
      await command('POST', '/se/log', { type: 'browser' });
      await open('?on');
      await says('Repaso con Vega');
      const before = await run(`return history.length`);
      await run(`const g = window.__google; g.events([g.at('12:00', '13:00', { title: 'TESTIGO <img src=x onerror="window.__pwned=1"> [enlace](https://malo.test) \\u202eoculto', place: 'https://malo.test/TESTIGO', calendar: '<b>TESTIGO</b>', guests: 1 })])`);
      await click('Actualizar');
      await says('⟦U+202E⟧');
      await says('[enlace](https://malo.test)');
      assert.equal(await run(`return document.querySelectorAll('.agenda img, .agenda a, .agenda b').length + (window.__pwned ?? 0)`), 0);
      await shot('17-texto-ajeno');
      const kept = `return Promise.all([caches.keys(), indexedDB.databases()]).then(([c, d]) => JSON.stringify([{ ...localStorage }, { ...sessionStorage }, document.cookie, c, d.map((x) => x.name), location.href, history.state, document.title]))`;
      assert.doesNotMatch(await run(kept), /testigo|vega@/i);
      assert.equal(await run(`return history.length`), before);
      assert.doesNotMatch(JSON.stringify(await command('POST', '/se/log', { type: 'browser' })), /testigo/i);
      await run(`window.__google.leave()`);
      assert.doesNotMatch(await run(`return document.body.innerHTML`), /TESTIGO/);
    });

    await t.test('sin capacidad, en Mac, en el navegador y sin conexión no se ofrece ni se pide nada', async () => {
      for (const [query, away, words] of [['?old', 'old', 'versiones distintas'], ['?host=mac', 'mac', 'En Mac todavía no'], ['?host=web', 'web', 'delante del ordenador donde está omaBOT']]) {
        await open(query);
        await says(words);
        assert.equal(await run(`return !!document.querySelector('[data-away="${away}"]') && !document.querySelector('.google button')`), true);
        assert.deepEqual(await calls(), []);
        await shot(`estado-${away}`);
      }
      await open('?on');
      await says('Repaso con Vega');
      await run(`window.__google.connection('disconnected')`);
      await says('Sin conexión con omaBOT');
      assert.doesNotMatch(await text(), /Repaso con Vega/);
      await run(`window.__google.connection('connected')`);
      await says('Repaso con Vega');
    });

    await t.test('480 px, pieles, tema claro, accesibilidad y sin movimiento', async () => {
      const axe = readFileSync(new URL('../node_modules/axe-core/axe.min.js', import.meta.url), 'utf8');
      await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
      const audit = async (label: string) => {
        assert.deepEqual(await run(`${axe}; return axe.run('.google', { runOnly: ['wcag2a', 'wcag2aa'] }).then((r) => r.violations.map((v) => v.id + ': ' + v.nodes.map((n) => n.target + ' ' + n.failureSummary).join(' | ')))`), [], label);
        assert.equal(await run(`const p = document.querySelector('.page'); return p.scrollWidth <= p.clientWidth`), true, `${label}: cabe`);
        assert.deepEqual(await run(`return [...document.querySelectorAll('.google button, .google summary')].filter((e) => e.offsetHeight < 32).map((e) => e.textContent)`), [], `${label}: tamaños`);
        assert.equal(await run(`return document.getAnimations().filter((a) => a.playState === 'running').length`), 0, `${label}: quieto`);
      };
      for (const skin of ['noche', 'grafito', 'calido', 'claro']) {
        for (const width of [1100, 480]) {
          await cdp('Emulation.setDeviceMetricsOverride', { width, height: 900, deviceScaleFactor: 1, mobile: false });
          const name = `${skin}-${width}`;
          await open(`?skin=${skin}`);
          await says('Conectar Google');
          await audit(`${name} inicio`);
          await click('Conectar Google');
          await says('Paso 1');
          await audit(`${name} antes`);
          await click('Entendido, seguir');
          await audit(`${name} abrir`);
          await click('Ya estoy dentro');
          await says('personal-mode-app');
          await audit(`${name} proyecto`);
          await click('Ya sé cuál es');
          await says('Paso 4');
          await audit(`${name} llave`);
          await shot(`${name}-llave`);
          await click('Ya veo los dos textos');
          await click('Seguir');
          await says('Pega aquí el secreto.');
          await audit(`${name} copiar`);
          await shot(`${name}-copiar`);
          await type('[data-id]', ID);
          await type('[data-secret]', SECRET);
          await click('Seguir');
          await says('Paso 6');
          await audit(`${name} encender`);
          await shot(`${name}-encender`);
          await click('Ya está encendido');
          await click('Continuar en el navegador');
          await says('Te esperamos');
          await run(`document.querySelector('.google details').open = true`);
          await audit(`${name} esperando`);
          await shot(`${name}-esperando`);
          await run(`window.__google.finish('bad_key')`);
          await says('no reconoce esa llave');
          await audit(`${name} problema`);
          await shot(`${name}-problema`);
          await open(`?on&skin=${skin}`);
          await says('Repaso con Vega');
          await audit(`${name} agenda`);
          await shot(`${name}-agenda`);
          await click('Desconectar');
          await audit(`${name} desconectar`);
        }
      }
    });
  } finally {
    if (session && driver?.exitCode === null) await fetch(`${base}/session/${session}`, { method: 'DELETE' }).catch(() => {});
    driver?.kill('SIGTERM');
    await vite.close();
  }

  async function until(probe: () => Promise<unknown>, what = ''): Promise<void> {
    const deadline = Date.now() + 10_000;
    let last: unknown;
    while (Date.now() < deadline) {
      if (driver && driver.exitCode !== null) throw new Error(`ChromeDriver terminó (${driver.exitCode})`);
      try { if (await probe()) return; } catch (error) { last = error; }
      await new Promise((resolve) => setTimeout(resolve, 40));
    }
    throw new Error(`Se agotó la espera: ${what}${last ? ` (${last})` : ''}`);
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const { port } = server.address() as { port: number };
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return port;
}
