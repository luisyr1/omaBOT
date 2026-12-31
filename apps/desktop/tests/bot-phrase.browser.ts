// Crear un agente con una frase (#1605) en la vista real de «Nuevo agente», con un daemon de mentira: pedirlo,
// leerlo, retocarlo, ajustarlo, crearlo, y cada forma de que salga mal, también con una respuesta maliciosa.
// Con OMABOT_PHRASE_CAPTURES=<carpeta> guarda capturas a 1100 y 480 px.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createServer as createNetServer, type AddressInfo } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { permissionInfo } from '../src/lib/bot-draft.ts';
import { MASCOT_COLORS } from '../src/lib/mascotPalette.ts';
import type { BotDraft } from '../src/lib/types.ts';
import { TOOL_CAPS } from './fixtures/tool-caps.ts';
import { createServer } from './vite-server.ts';

const ENTER = '\uE007';
const PHRASE = 'Que me resuma mis notas cada semana';
const DRAFT: BotDraft = {
  name: 'Cuaderno',
  mascot: { kind: 'pixel', shape: 'hoja', material: 'felt', style: 'solido', color: '#9ece6a', eyes: 'puntos', gaze: 'frente', accessory: 'glasses' },
  soul: 'Eres ordenado y vas al grano. Hablas con calma y sin adornos.',
  instructions: '- Lee las notas de la semana.\n- Resume lo importante en diez líneas.\n- Pregunta antes de dar algo por cerrado.',
  engine: 'default', skills: ['informe-semanal'],
  permissions: [{ capability: 'local_notes', reason: 'Para leer las notas que quieres resumir.' }, { capability: 'skills', reason: 'Para usar las habilidades que le propongo.' }],
};

test('Un agente con una frase', { timeout: 300_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_PHRASE_CAPTURES;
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
    const press = (key: string) => command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value: key }, { type: 'keyUp', value: key }] }] });
    const text = (selector = 'body') => run<string>(`return (document.querySelector(arguments[0])?.innerText ?? '').replace(/\\s+/g, ' ').trim()`, selector);
    const has = (words: string) => until(async () => (await text()).includes(words), words);
    /** A ritmo de persona: pasado el rato en que se ignora un segundo golpe. */
    const click = (label: string) => until(() => run(`const b = [...document.querySelectorAll('button')].find((b) => !b.disabled && (b.getAttribute('aria-label') ?? b.textContent).trim().startsWith(arguments[0])); window.__phrase?.later(); b?.click(); return !!b`, label), label);
    const type = (selector: string, value: string) => run(`const e = document.querySelector(arguments[0]); e.value = arguments[1]; e.dispatchEvent(new Event('input', { bubbles: true }))`, selector, value);
    const value = (selector: string) => run<string>(`return document.querySelector(arguments[0]).value`, selector);
    const focused = () => run<string>(`return document.activeElement.id || document.activeElement.textContent.trim()`);
    const calls = (kind: string) => run<any[]>(`return window.__phrase.calls.filter((call) => call.type === arguments[0])`, kind);
    const reply = (outcome: unknown) => run(`window.__phrase.reply(arguments[0])`, outcome);
    const boxes = () => run<[string, boolean][]>(`return [...document.querySelectorAll('.need')].map((n) => [n.querySelector('strong').firstChild.textContent, n.querySelector('input').checked])`);
    const settled = () => until(() => run(`return document.getAnimations().every((a) => a.playState !== 'running')`), 'fin del movimiento');
    const shoot = async (name: string, wait = true) => {
      if (!captures) return;
      if (wait) { await new Promise((resolve) => setTimeout(resolve, 1700)); await settled(); }
      await mkdir(captures, { recursive: true });
      await writeFile(path.join(captures, `${name}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
    };
    const fits = async (what: string) => assert.equal(await run(`return document.documentElement.scrollWidth <= innerWidth && [...document.querySelectorAll('.page')].every((p) => p.scrollWidth <= p.clientWidth)`), true, `${what}: sin desbordamiento`);
    const open = async (query = '', width = 1100, height = 860) => {
      await cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/bot-phrase.html?${query}` });
      await until(() => run(`return document.querySelector('h1')`), 'vista');
    };
    /** Escribe la frase y la pide. */
    const ask = async (phrase = PHRASE) => {
      const before = (await calls('draft')).length;
      await type('#bot-phrase', phrase);
      await click('Proponme un agente');
      await until(async () => (await calls('draft')).length === before + 1, 'pedida');
    };
    const propose = async (draft: BotDraft = DRAFT, discarded = 0) => {
      await ask();
      await reply({ kind: 'ready', draft, discarded });
      await until(() => run(`return document.querySelector('#bot-draft-name')`), 'propuesta');
    };

    await t.test('la carga inicial bloquea entradas hasta recibir los archivos', async () => {
      await open('editar&tabs&carga-lenta');
      await has('Cargando la ficha y sus archivos');
      assert.equal(await run("return document.querySelector('.history-lock').disabled"), true);
      assert.equal(await run("return document.querySelector('input[placeholder^=Pixel]').matches(':disabled')"), true);
      assert.equal(await run("return !!document.querySelector('.saved')"), false);
      await run('window.__phrase.releaseFiles()');
      await until(() => run("return !document.querySelector('.history-lock').disabled"), 'archivos cargados');
      await until(() => run("return document.querySelector('.saved')?.textContent.includes('Todo guardado')"), 'estado guardado');
      await until(() => run("return document.activeElement === document.querySelector('input[placeholder^=Pixel]')"), 'foco en el nombre');
      await click('Alma');
      assert.equal(await value('textarea.mono-ish'), 'Breve');
      await type('textarea.mono-ish', 'Texto conservado');
      assert.equal(await value('textarea.mono-ish'), 'Texto conservado');
    });

    await t.test('un conflicto al guardar conserva la ficha aunque se intente navegar', async () => {
      await open('editar&tabs&retirada');
      await click('General');
      await type('input[placeholder^="Pixel"]', 'Nombre conservado');
      assert.equal(await run("return document.querySelector('.edit textarea').readOnly"), false);
      await run('window.__phrase.holdSave()');
      await click('Guardar cambios');
      await until(async () => (await calls('update')).length === 1, 'guardado iniciado');
      assert.equal(await run("return document.querySelector('.edit textarea').readOnly"), true);
      await run('window.__phrase.leave()');
      assert.equal(await run("return window.__phrase.view()"), 'agent');
      await run('window.__phrase.revoke()');
      await run('window.__phrase.releaseSave()');
      await has('La configuración del agente ha cambiado');
      assert.equal(await run("return document.querySelector('.edit textarea').readOnly"), false);
      assert.equal(await value('input[placeholder^="Pixel"]'), 'Nombre conservado');
      assert.equal(await run("return window.__phrase.view()"), 'agent');
      assert.equal((await calls('open-chat')).length, 0);
      await click('Historial');
      await run("document.querySelector('.edit textarea').focus()");
      await press('x');
      assert.equal(await value('.edit textarea'), 'x');
    });

    await t.test('al aceptar una propuesta se conserva el cambio concurrente de otro cliente', async () => {
      await open('editar&tabs&dos-clientes');
      await click('Historial');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      await click('Dejar pendiente');
      await click('Aceptar');
      await run('window.__phrase.holdAcceptance()');
      await click('Confirmar y aplicar');
      await until(async () => (await calls('accept')).length === 1, 'aceptación iniciada');
      assert.deepEqual((await run('return window.__phrase.serverBot()')).capabilities, ['local_notes']);
      await run('window.__phrase.changeFromOtherClient()');
      const changed = await run('return window.__phrase.serverBot()');
      await run('window.__phrase.releaseAcceptance()');
      await has('Aplicada');
      await click('General');
      assert.equal(await value('input[placeholder^="Pixel"]'), 'Tilo actualizado');
      assert.equal(await value('input[placeholder^="~/Documentos"]'), '/proyecto-b');
      await click('Alma');
      await type('textarea.mono-ish', 'Solo cambia el alma');
      await click('Guardar cambios');
      await until(async () => (await calls('update')).length === 1, 'ficha guardada');
      const [update] = await calls('update');
      assert.equal(update.expected.workdir, '/proyecto-b');
      assert.equal(update.spec.workdir, '/proyecto-b');
      assert.equal(update.spec.name, 'Tilo actualizado');
      assert.equal(update.spec.template, 'writer');
      assert.equal(update.spec.is_front, false);
      assert.equal(update.spec.keep_mascot, true);
      assert.deepEqual(update.expected.mascot, changed.mascot);
      assert.deepEqual(update.spec.mascot, changed.mascot);
      assert.deepEqual(update.expected.capabilities, []);
      assert.deepEqual(update.spec.capabilities, []);
      await until(() => run("return window.__phrase.view() === 'chat'"), 'guardado terminado');
      const saved = await run('return window.__phrase.serverBot()');
      assert.equal(saved.workdir, '/proyecto-b');
      assert.deepEqual(saved.mascot, changed.mascot);
      assert.deepEqual(saved.capabilities, []);
    });

    await t.test('una caché de textos actualizada al abrir permite guardar', async () => {
      await open('editar&tabs&cache-actualizada');
      await until(() => run("return !document.querySelector('.history-lock').disabled"), 'archivos cargados');
      await click('General');
      await type('input[placeholder^="Pixel"]', 'Tilo nuevo');
      await click('Guardar cambios');
      await until(async () => (await calls('update')).length === 1, 'ficha guardada');
      await until(() => run("return window.__phrase.view() === 'chat'"), 'guardado terminado');
    });

    await t.test('la frase admite escritura sin conexión y no envía el borrador anterior', async () => {
      await open('editar&tabs');
      await click('Historial');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      await run('window.__phrase.connected(false)');
      await has('Sin conexión. Conservamos');
      await run("const e = document.querySelector('.edit textarea'); e.focus(); e.setSelectionRange(e.value.length, e.value.length)");
      await press('x');
      assert.equal(await value('.edit textarea'), 'Que sea más brevex');
      await run('window.__phrase.connected(true)');
      await has('Este borrador corresponde a la frase anterior');
      assert.equal(await value('.edit textarea'), 'Que sea más brevex');
      assert.equal(await run("return document.querySelector('.edit button.primary').disabled"), true);
      await run("document.querySelector('.edit button.primary').click()");
      assert.equal((await calls('pending')).length, 0);
    });

    await t.test('Historial conserva las correcciones al consultar Permisos y reconectar', async () => {
      await open('editar&tabs');
      await click('Historial');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      await type('.edit fieldset textarea', 'Dos frases');
      assert.equal(await run("return document.querySelector('.edit fieldset input').checked"), false);
      await run("document.querySelector('.edit fieldset input').click()");
      await click('Permisos');
      await until(() => run("return !document.querySelector('.edit').getClientRects().length"), 'oculto');
      await click('Historial');
      await has('Corrige el borrador');
      await run('window.__phrase.connected(false)');
      await has('Sin conexión. Conservamos');
      assert.equal(await run("return document.querySelector('.edit button.primary').disabled"), true);
      await run('window.__phrase.connected(true)');
      assert.equal(await value('.edit textarea'), 'Que sea más breve');
      assert.equal(await value('.edit fieldset textarea'), 'Dos frases');
      assert.equal((await calls('cancel')).length, 0);
      await run('window.__phrase.leave()');
      await until(() => run("return document.querySelector('dialog[open]')"), 'aviso al salir');
      await run("Array.from(document.querySelectorAll('dialog[open] button')).find(b => b.textContent.trim() === 'Seguir editando').click()");
      await until(() => run("return !document.querySelector('dialog[open]')"), 'diálogo cerrado');
      assert.equal(await value('.edit fieldset textarea'), 'Dos frases');
      assert.equal(await run("return document.querySelector('.edit fieldset input').checked"), true);
      await click('General');
      await type('input[placeholder^="Pixel"]', 'Tilo nuevo');
      await click('Guardar cambios');
      await until(async () => (await calls('update')).length === 1, 'ficha guardada');
      await has('El borrador por frase sigue abierto');
      assert.equal((await calls('open-chat')).length, 0);
      await click('Historial');
      assert.equal(await value('.edit fieldset textarea'), 'Dos frases');
      assert.equal(await run("return document.querySelector('.edit fieldset input').checked"), true);
      await click('Dejar pendiente');
      await has('Conceder · vault');
      assert.equal((await text()).includes('El borrador por frase sigue abierto'), false);
      await has('Sensible: cambia capacidades');
      assert.equal((await text()).includes('dev o coordination'), false);
      await click('Aceptar');
      assert.equal((await calls('accept')).length, 0);
      await run('window.__phrase.holdAcceptance()');
      await run('window.__phrase.holdFiles()');
      await click('Confirmar y aplicar');
      await until(async () => (await calls('accept')).length === 1, 'aceptación iniciada');
      assert.equal(await run("return document.querySelector('.history-lock').disabled"), true);
      assert.equal(await run("return document.querySelector('[role=tab]').matches(':disabled')"), true);
      await run('window.__phrase.releaseAcceptance()');
      await until(async () => (await calls('files')).length >= 2, 'recarga iniciada');
      assert.equal(await run("return document.querySelector('.history-lock').disabled"), true);
      await run('window.__phrase.releaseFiles()');
      await has('Aplicada');
      assert.equal(await run("return document.querySelector('.history-lock').disabled"), false);
      assert.equal(await value('.edit textarea'), '');
      await type('.edit textarea', 'Una frase nueva');
      assert.equal((await text()).includes('El borrador por frase sigue abierto'), false);
      await type('.edit textarea', '');
      await click('Alma');
      const originalSoul = await value('textarea.mono-ish');
      await type('textarea.mono-ish', 'Edición conservada');
      assert.equal(await value('textarea.mono-ish'), 'Edición conservada');
      await type('textarea.mono-ish', originalSoul);
      await run('window.__phrase.leave()');
      await until(() => run("return window.__phrase.view() === 'chat'"), 'salida tras aceptar');
      assert.equal(await run("return !!document.querySelector('dialog[open]')"), false);
      assert.equal((await calls('accept')).length, 1);
    });

    await t.test('guardar la mascota con un borrador abierto actualiza la base del siguiente guardado', async () => {
      await open('editar&tabs');
      await click('Historial');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      await type('.edit fieldset textarea', 'Dos frases');
      assert.equal(await run("return document.querySelector('.edit fieldset input[value=vault]').checked"), false);
      await click('General');
      const initialColor = await run("return document.querySelector('input[name=mascot-color]:checked').value");
      await run("document.querySelector('input[name=mascot-color]:not(:checked)').click()");
      await click('Guardar cambios');
      await has('El borrador por frase sigue abierto');
      await until(() => run("return document.querySelector('.saved')?.textContent.includes('Todo guardado')"), 'estado guardado');
      const first = (await calls('update'))[0];
      assert.notEqual(first.spec.keep_mascot, true);
      await run("document.querySelector(`input[name=mascot-color][value='${arguments[0]}']`).click()", initialColor);
      await click('Guardar cambios');
      await until(async () => (await calls('update')).length === 2, 'segundo guardado');
      const second = (await calls('update'))[1];
      assert.notEqual(second.spec.keep_mascot, true);
      assert.deepEqual(second.expected.mascot, first.spec.mascot);
      assert.equal(second.spec.mascot.color, MASCOT_COLORS.find((color) => color.id === initialColor)?.hex);
      assert.notEqual(second.spec.mascot.color, first.spec.mascot.color);
      await until(() => run("return document.querySelector('.saved')?.textContent.includes('Todo guardado')"), 'segundo estado guardado');
      await click('Historial');
      await click('Dejar pendiente');
      await until(async () => (await calls('pending')).length === 1, 'borrador enviado');
      assert.deepEqual((await calls('pending'))[0].edit, { soul: 'Dos frases', add: [], remove: [] });
    });

    await t.test('el editor bloquea las entradas mientras espera el guardado', async () => {
      await open('editar&tabs');
      await click('General');
      await type('input[placeholder^="Pixel"]', 'Tilo nuevo');
      await run('window.__phrase.holdSave()');
      await run("document.querySelector('button[type=submit].primary').focus()");
      await click('Guardar cambios');
      await until(async () => (await calls('update')).length === 1, 'guardado iniciado');
      assert.equal(await run("return document.querySelector('.history-lock').disabled"), false);
      assert.equal(await run("return document.querySelector('form.page').getAttribute('aria-busy')"), 'true');
      assert.equal(await run("return document.activeElement === document.querySelector('button[type=submit].primary')"), true);
      assert.equal(await run("return document.querySelector('input[placeholder^=Pixel]').readOnly"), true);
      await run("document.querySelector('input[placeholder^=Pixel]').focus()");
      await press('x');
      assert.equal(await value('input[placeholder^="Pixel"]'), 'Tilo nuevo');
      await run('window.__phrase.releaseSave()');
      await until(() => run("return window.__phrase.view() === 'chat'"), 'guardado terminado');
    });

    await t.test('rechazar una propuesta ya enviada no deja un aviso de borrador', async () => {
      await open('editar&tabs');
      await click('Historial');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      await click('Dejar pendiente');
      await has('Tu cambio por frase');
      await click('Rechazar');
      await click('Rechazar');
      await has('Rechazada');
      assert.equal(await value('.edit textarea'), '');
      await type('.edit textarea', 'Una frase nueva');
      assert.equal((await text()).includes('El borrador por frase sigue abierto'), false);
      await type('.edit textarea', '');
      await run('window.__phrase.leave()');
      await until(() => run("return window.__phrase.view() === 'chat'"), 'salida tras rechazar');
      assert.equal(await run("return !!document.querySelector('dialog[open]')"), false);
    });

    await t.test('un daemon antiguo no recibe un guardado sin comprobación', async () => {
      await open('editar&tabs&viejo');
      await has('Actualiza el daemon para cargar la ficha de forma segura');
      assert.equal(await run("return document.querySelector('.history-lock').disabled"), true);
      assert.equal((await calls('update')).length, 0);
    });

    await t.test('retirar una capacidad fuera del editor bloquea guardar una ficha anterior', async () => {
      await open('editar&tabs&retirada');
      await click('Historial');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      await type('.edit fieldset textarea', 'Dos frases');
      await run("document.querySelector('.edit fieldset input[value=\"web\"]').click()");
      await run('window.__phrase.injectExternal()');
      await has('Ha llegado otra propuesta');
      await run("window.__phrase.resolveExternal('accepted')");
      await has('La base de este borrador ya no es válida');
      await click('General');
      await type('input[placeholder^="Pixel"]', 'Tilo nuevo');
      await click('Guardar cambios');
      await has('La configuración del agente ha cambiado');
      const updates = await calls('update');
      assert.equal(updates.length, 1);
      assert.ok(updates[0].capabilities.includes('vault'));
      assert.equal((await calls('open-chat')).length, 0);
      await click('Historial');
      assert.equal(await value('.edit textarea'), 'Que sea más breve');
      assert.equal(await value('.edit fieldset textarea'), 'Dos frases');
      assert.equal(await run("return document.querySelector('.edit fieldset input[value=\"web\"]').checked"), true);
      assert.equal((await calls('pending')).length, 0);
    });

    for (const decision of ['accepted', 'rejected']) await t.test(`una propuesta externa ${decision} conserva las correcciones hasta descartarlas`, async () => {
      await open('editar&tabs');
      await click('Historial');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      await type('.edit fieldset textarea', 'Dos frases');
      await run("document.querySelector('.edit fieldset input').click()");
      await run('window.__phrase.injectExternal()');
      await has('Ha llegado otra propuesta');
      assert.equal(await value('.edit fieldset textarea'), 'Dos frases');
      assert.equal(await run("return document.querySelector('.edit fieldset input').checked"), true);
      assert.equal(await run("return document.querySelector('.edit button.primary').disabled"), true);
      await run('window.__phrase.leave()');
      await until(() => run("return !!document.querySelector('dialog[open]')"), 'aviso al salir');
      await run("Array.from(document.querySelectorAll('dialog[open] button')).find(b => b.textContent.trim() === 'Seguir editando').click()");
      await until(() => run("return !document.querySelector('dialog[open]')"), 'diálogo cerrado');
      assert.equal(await value('.edit fieldset textarea'), 'Dos frases');
      assert.equal(await run("return document.querySelector('.edit fieldset input').checked"), true);
      await run('window.__phrase.resolveExternal(arguments[0])', decision);
      await has('La base de este borrador ya no es válida');
      assert.equal(await value('.edit textarea'), 'Que sea más breve');
      assert.equal(await value('.edit fieldset textarea'), 'Dos frases');
      assert.equal(await run("return document.querySelector('.edit fieldset input[value=\"vault\"]').checked"), true);
      assert.equal(await run("return document.querySelector('.edit fieldset input[value=\"memory\"]').checked"), false);
      assert.equal(await run("return document.querySelector('.edit button.primary').disabled"), true);
      await click('Descartar borrador');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      assert.deepEqual(await run("return [...document.querySelectorAll('.edit fieldset input')].map(e => e.checked)"), [false, false]);
      assert.equal((await calls('pending')).length, 0);
    });

    await t.test('editar por frase separa la propuesta del consentimiento y descarta respuestas tardías', async () => {
      await open('editar');
      await type('.edit textarea', 'Que sea más breve');
      await run('window.__phrase.hold()');
      await click('Proponer cambios');
      await click('Cancelar consulta');
      await run('window.__phrase.release()');
      assert.equal((await calls('cancel')).length, 1);
      assert.equal(await run("return !!document.querySelector('.edit fieldset')"), false);
      assert.equal(await value('.edit textarea'), 'Que sea más breve');
      await click('Proponer cambios');
      await has('Corrige el borrador');
      await type('fieldset textarea', 'Dos frases');
      await type('.edit textarea', 'Que escriba en verso');
      await has('Este borrador corresponde a la frase anterior');
      assert.equal(await run("return document.querySelector('.edit button.primary').disabled"), true);
      assert.equal((await calls('pending')).length, 0);
      await click('Recuperar la frase anterior');
      assert.equal(await value('fieldset textarea'), 'Dos frases');
      assert.deepEqual(await run("return [...document.querySelectorAll('fieldset input')].map(e => e.checked)"), [false, false]);
      await run("document.querySelector('fieldset input').click()");
      await click('Descartar y pedir otro');
      await has('Corrige el borrador');
      await type('fieldset textarea', 'Dos frases');
      await shoot('editar-por-frase');
      await click('Dejar pendiente');
      await has('Tu cambio por frase');
      assert.deepEqual((await calls('pending'))[0].edit, { soul: 'Dos frases', add: [], remove: [] });
      await click('Rechazar');
      await click('Rechazar');
      await has('Rechazada');
      await run('window.__phrase.broken(true)');
      await type('.edit textarea', 'Que sea más breve');
      await click('Proponer cambios');
      await has('No hay IA disponible');
      assert.equal(await value('.edit textarea'), 'Que sea más breve');
      await run('window.__phrase.broken(false)');
      await click('Proponer cambios');
      await click('Dejar pendiente');
      await has('Tu cambio por frase');
      await run('window.__phrase.inbox()');
      await has('Revisar cambios');
      assert.equal(await run("return [...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Aceptar')"), false);
      await click('Revisar cambios');
      await has('Muy breve');
      await click('Aceptar');
      assert.equal((await calls('accept')).length, 0);
      await click('Confirmar y aplicar');
      await has('Aplicada');
      assert.equal((await calls('accept')).length, 1);
      await type('.edit textarea', 'Que sea más breve');
      await run('window.__phrase.hold()');
      await click('Proponer cambios');
      await has('Cancelar consulta');
      await run('window.__phrase.switchBot()');
      await run('window.__phrase.release()');
      assert.equal(await value('.edit textarea'), '');
      assert.equal(await run("return !!document.querySelector('.edit fieldset')"), false);
      await open('editar&viejo');
      await has('no admite cambios por frase');
      assert.equal((await calls('edit')).length, 0);
      await open('editar&aux=ninguno');
      await has('Consulta una plantilla');
      assert.equal((await calls('edit')).length, 0);
    });

    await t.test('una frase, una llamada: dice antes qué gasta y nada se crea hasta pulsar', async () => {
      await open();
      await has('Claude Code: gasta una consulta de tu cuenta');
      await shoot('inicio-1100');
      await click('Que corrija mis correos');
      assert.equal(await value('#bot-phrase'), 'Que corrija mis correos sin cambiar mi tono');
      assert.equal((await calls('draft')).length, 0, 'un ejemplo solo rellena');
      await type('#bot-phrase', PHRASE);
      await run(`document.querySelector('#bot-phrase').focus()`);
      await press(ENTER);
      await until(async () => (await calls('draft')).length === 1, 'pedida');
      await until(async () => await focused() === 'Cancelar', 'el foco va a Cancelar');
      const first = await run<string>(`return document.querySelector('.stage svg').outerHTML`);
      await new Promise((resolve) => setTimeout(resolve, 2100));
      assert.notEqual(await run(`return document.querySelector('.stage svg').outerHTML`), first, 'la mascota se va formando');
      await shoot('formandose-1100', false);
      const [{ phrase, expected_engine: engine }] = await calls('draft');
      assert.deepEqual([phrase, engine], [PHRASE, 'claude']);
      await reply({ kind: 'ready', draft: DRAFT });
      await until(() => run(`return document.querySelector('#bot-draft-name')`), 'propuesta');
      assert.equal(await focused(), 'Así sería. Cambia lo que quieras antes de crearlo.');
      assert.equal((await calls('create')).length, 0);
      await fits('propuesta');
      await shoot('propuesta-1100');
    });

    await t.test('los permisos no vienen marcados y solo se conceden los que marca la persona', async () => {
      await open();
      await propose();
      assert.deepEqual(await boxes(), [['Leer tus notas', false], ['Usar habilidades', false]]);
      await has('Se creará sin los 2 permisos');
      await run(`document.querySelector('.needs').scrollIntoView({ block: 'center' })`);
      await shoot('permisos-1100');
      await click('Crear agente');
      await until(async () => (await calls('create')).length === 1, 'creado');
      const [{ spec }] = await calls('create');
      assert.deepEqual(spec.capabilities, []);
      assert.deepEqual([spec.name, spec.soul, spec.is_front, spec.mascot.kind, spec.mascot.accessory], ['Cuaderno', DRAFT.soul, false, 'hoja', 'glasses']);
      assert.equal((await calls('skills')).length, 0, 'sin permiso no se activan');
      await until(async () => await run('return window.__phrase.phrase()') === '', 'la siguiente empieza de cero');

      await open();
      await propose();
      await run(`document.querySelectorAll('.need input')[1].click()`);
      await type('#bot-draft-name', '  Mi   libreta ');
      await click('Crear agente');
      await until(async () => (await calls('skills')).length === 1, 'habilidades');
      const [{ spec: chosen }] = await calls('create');
      assert.deepEqual([chosen.name, chosen.capabilities], ['Mi libreta', ['skills']]);
      assert.deepEqual((await calls('skills'))[0].skills, ['informe-semanal']);
    });

    await t.test('una respuesta maliciosa no concede nada ni cuela HTML', async () => {
      await open();
      const markup = '<img src=x onerror="window.__owned = 1"><script>window.__owned = 1</script>';
      await propose({
        ...DRAFT, name: 'Faro', soul: markup, instructions: markup, skills: [markup],
        permissions: [
          { capability: 'dev', reason: markup, granted: true, checked: true } as never,
          { capability: 'todo', reason: 'Lo necesito.' }, { capability: 'plugin:inventado', reason: 'Lo necesito.' }, { capability: '__proto__', reason: 'Lo necesito.' },
        ],
      }, 3);
      assert.deepEqual(await boxes(), [['Programar', false]], 'solo lo que la app sabe explicar, y sin marcar');
      assert.match(await text('.need'), /<img src=x/, 'se lee como texto');
      assert.match(await text('.need'), /Acceso delicado.*Cambia código/);
      await has('He quitado 3 cosas que la IA proponía y no existen');
      await run(`document.querySelector('.needs').scrollIntoView({ block: 'center' })`);
      await shoot('maliciosa-1100');
      assert.deepEqual(await run(`return [document.querySelectorAll('.proposal img, .proposal script').length, window.__owned ?? null]`), [0, null]);
      await click('Crear agente');
      await until(async () => (await calls('create')).length === 1, 'creado');
      assert.deepEqual((await calls('create'))[0].spec.capabilities, []);
      assert.equal((await calls('skills')).length, 0);
    });

    await t.test('se ajusta con otra frase, se ve qué cambia y se puede volver', async () => {
      await open();
      await propose();
      await run(`document.querySelectorAll('.need input')[0].click(); document.querySelectorAll('.need input')[1].click()`);
      await type('#bot-draft-name', 'Rosco');
      await type('#bot-change', 'Más serio y que busque en internet');
      await click('Cambiarlo');
      await until(async () => (await calls('draft')).length === 2, 'pedido');
      const wish = (await calls('draft'))[1];
      assert.deepEqual([wish.phrase, wish.change, wish.current.name, wish.current.mascot.shape], [PHRASE, 'Más serio y que busque en internet', 'Rosco', 'hoja']);
      assert.equal(await run(`return document.querySelector('#bot-draft-name').matches(':disabled')`), true, 'no se escribe sobre lo que va a cambiar');
      await reply({ kind: 'ready', draft: { ...DRAFT, name: 'Rosco', soul: 'Eres ordenado y serio.', skills: [], permissions: [DRAFT.permissions[0], { capability: 'web', reason: 'Para buscar lo que falte.' }] } });
      await until(async () => (await text('.changes')).startsWith('Qué ha cambiado'), 'cambios');
      assert.deepEqual(await run(`return [...document.querySelectorAll('.changes dt')].map((d) => d.textContent)`), ['Personalidad', 'Habilidades', 'Permisos que pediría']);
      assert.deepEqual(await boxes(), [['Leer tus notas', true], ['Buscar en internet', false]], 'lo nuevo llega sin marcar');
      await shoot('ajustada-1100');
      await click('Volver a la propuesta anterior');
      await until(async () => (await boxes())[1]?.[0] === 'Usar habilidades', 'de vuelta');
      assert.deepEqual(await boxes(), [['Leer tus notas', true], ['Usar habilidades', false]]);
      assert.equal(await value('#bot-draft-name'), 'Rosco', 'conserva lo retocado a mano');

      await click('Proponme otro');
      await until(async () => (await calls('draft')).length === 3, 'otro');
      const another = (await calls('draft'))[2];
      assert.deepEqual([another.change ?? null, another.current.name], [null, 'Rosco']);
      await click('Cancelar');
      await has('Tu propuesta sigue como estaba');
      assert.equal(await value('#bot-draft-name'), 'Rosco');
      await reply({ kind: 'ready', draft: { ...DRAFT, name: 'Tarde' } });
      assert.equal(await value('#bot-draft-name'), 'Rosco', 'lo que llega tarde no cambia nada');
      assert.equal((await calls('cancel'))[0].id, another.id);
    });

    const mark = (label: string) => until(() => run(`const n = [...document.querySelectorAll('.need')].find((n) => n.querySelector('strong').firstChild.textContent === arguments[0]); n?.querySelector('input').click(); return !!n`, label), label);
    const need = (capability: string) => ({ capability, reason: `Para probar ${capability}.` });
    const change = async (draft: BotDraft, work = 'Cambiarlo') => {
      const before = (await calls('draft')).length;
      if (work === 'Cambiarlo') await type('#bot-change', 'Otra cosa');
      await click(work);
      await until(async () => (await calls('draft')).length === before + 1, 'pedido');
      await reply({ kind: 'ready', draft });
      await until(() => run(`return document.querySelector('.proposal').getAttribute('aria-busy') === 'false'`), 'cambiada');
    };

    await t.test('una habilidad nueva no se activa con un permiso marcado para otras', async () => {
      await open();
      await propose();
      await mark('Usar habilidades');
      await change({ ...DRAFT, skills: ['informe-semanal', 'buscar-fuentes'] });
      assert.deepEqual(await boxes(), [['Leer tus notas', false], ['Usar habilidades', false]]);
      await click('Crear agente');
      await until(async () => (await calls('create')).length === 1, 'creado');
      await until(async () => await run('return window.__phrase.phrase()') === '', 'terminado');
      assert.equal((await calls('skills')).length, 0);

      await open();
      await propose();
      await mark('Usar habilidades');
      await change({ ...DRAFT, soul: 'Eres serio.' });
      assert.deepEqual((await boxes())[1], ['Usar habilidades', true], 'si no hay ninguna nueva, sigue marcado');
    });

    await t.test('otro agente llega sin nada marcado', async () => {
      await open();
      await propose();
      await mark('Leer tus notas');
      await mark('Usar habilidades');
      await change({ ...DRAFT, name: 'Brújula' }, 'Proponme otro');
      assert.deepEqual((await boxes()).map(([, on]) => on), [false, false]);
      await click('Volver a la propuesta anterior');
      assert.deepEqual((await boxes()).map(([, on]) => on), [false, false]);
    });

    await t.test('solo se concede lo que se ve, y una propuesta descartada no deja rastro', async () => {
      await open();
      await propose({ ...DRAFT, skills: [], permissions: [need('plugin:forja')] });
      await mark('Complemento forja');
      await run(`window.__phrase.plugins(['avisos'])`);
      await has('Ningún permiso: le basta con hablar contigo');
      await click('Crear agente');
      await until(async () => (await calls('create')).length === 1, 'creado');
      assert.deepEqual((await calls('create'))[0].spec.capabilities, []);

      await open();
      await propose({ ...DRAFT, skills: [], engine: 'openrouter', permissions: [need('plugin:forja'), need('web')] });
      await mark('Complemento forja');
      await mark('Buscar en internet');
      await click('Ajustar en detalle');
      await has('De tu frase');
      await click('Atrás');
      await until(() => run(`return document.querySelector('#bot-draft-name')`), 'propuesta');
      await click('Empezar de nuevo');
      await click('Redactor');
      await has('Plantilla «Redactor»');
      assert.equal(await value('input[maxlength="40"]'), '');
      await type('input[maxlength="40"]', 'Pluma');
      await click('Crear agente');
      await until(async () => (await calls('create')).length === 1, 'creado');
      const [{ spec }] = await calls('create');
      assert.deepEqual([spec.name, spec.capabilities, spec.template, spec.engine ?? 'default'], ['Pluma', ['memory'], 'writer', 'default']);
    });

    await t.test('el formulario completo enseña todo lo que se marcó en la propuesta', async () => {
      const offered = TOOL_CAPS.filter((cap) => permissionInfo(cap, []));
      assert.equal(offered.length, 16);
      await open();
      await propose({ ...DRAFT, skills: [], permissions: offered.map(need) });
      await run(`document.querySelectorAll('.need input').forEach((box) => box.click())`);
      await click('Ajustar en detalle');
      await has('De tu frase');
      const checked = `[...document.querySelectorAll('.caps.grid .toggle input:checked')]`;
      assert.equal(await run(`return ${checked}.length`), offered.length);
      // Quitar «Programar» o «Coordinar» suelta los que van incluidos: hacen falta varias pasadas.
      await until(() => run(`${checked}.forEach((box) => box.click()); return ${checked}.length === 0`), 'todo desmarcado');
      await click('Crear agente');
      await until(async () => (await calls('create')).length === 1, 'creado');
      assert.deepEqual((await calls('create'))[0].spec.capabilities, [], 'no queda ninguna sin casilla');
    });

    await t.test('un doble clic o un doble Intro pide una vez y no la cancela', async () => {
      const twice = async (selector: string) => {
        const at = await run(`const r = document.querySelector(arguments[0]).getBoundingClientRect(); return { x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) }`, selector);
        await command('POST', '/actions', { actions: [{ type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' }, actions: [{ type: 'pointerMove', duration: 0, ...at },
          ...[0, 1].flatMap(() => [{ type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 }, { type: 'pause', duration: 120 }])] }] });
      };
      const still = async (what: string) => {
        await has('Cancelar');
        assert.deepEqual([(await calls('draft')).length, (await calls('cancel')).length], [1, 0], what);
      };
      await open();
      await type('#bot-phrase', PHRASE);
      await until(() => run(`return !document.querySelector('.go .btn').disabled`), 'listo');
      await twice('.go .btn');
      await still('doble clic');
      await run(`window.__phrase.later()`);
      await twice('.go .btn');
      await until(async () => (await calls('cancel')).length === 1, 'cancelada');
      assert.equal((await calls('draft')).length, 1, 'cancelar con un doble clic no lo vuelve a pedir');

      await open();
      await type('#bot-phrase', PHRASE);
      await until(() => run(`return !document.querySelector('.go .btn').disabled`), 'listo');
      await run(`document.querySelector('#bot-phrase').focus()`);
      await press(ENTER);
      await press(ENTER);
      await still('doble Intro');
    });

    await t.test('salir mientras se crea no lo crea dos veces', async () => {
      await open();
      await propose();
      await run(`window.__phrase.hold()`);
      await click('Crear agente');
      await until(async () => (await calls('create')).length === 1, 'enviado');
      await run(`window.__phrase.mounted(false)`);
      await until(() => run(`return !document.querySelector('h1')`), 'fuera');
      await run(`window.__phrase.mounted(true)`);
      await has('Creando…');
      await run(`document.querySelector('.proposal').requestSubmit()`);
      await run(`window.__phrase.release()`);
      await until(() => run(`return document.querySelector('#bot-phrase')`), 'de cero');
      assert.equal((await calls('create')).length, 1);

      // Guardado, pero el acuse se perdió y además se salió de la vista.
      await open();
      await propose();
      await run(`window.__phrase.cut()`);
      await click('Crear agente');
      await has('se perdió la conexión');
      await run(`window.__phrase.mounted(false)`);
      await until(() => run(`return !document.querySelector('h1')`), 'fuera');
      await run(`window.__phrase.mounted(true)`);
      await click('Crear agente');
      await until(async () => await run('return window.__phrase.phrase()') === '', 'terminado');
      assert.deepEqual(await run('return window.__phrase.team()'), ['Tilo', 'Cuaderno']);
    });

    await t.test('volver del detalle avisa de lo que se pierde', async () => {
      await open();
      await propose();
      await click('Ajustar en detalle');
      await has('Habilidades de tu propuesta: informe-semanal. Se activarán si marcas «Usar skills».');
      await type('input[placeholder^="~/Documentos"]', '~/Notas');
      await click('Atrás');
      await has('La propuesta no guarda la carpeta');
      assert.equal(await value('input[placeholder^="~/Documentos"]'), '~/Notas');
      await click('Atrás');
      await until(() => run(`return document.querySelector('#bot-draft-name')`), 'propuesta');
    });

    await t.test('lo que el daemon no admite no parece un corte, y Codex app-server se avisa antes', async () => {
      await open('aux=app');
      await has('Codex (app-server), que no sirve para esto');
      await open();
      await propose();
      await type('.part:nth-of-type(2) textarea', 'a'.repeat(9000));
      await type('#bot-change', 'Más corto');
      await click('Cambiarlo');
      await has('omaBOT no lo ha admitido');
      await has('demasiado largas para cambiarlas con una frase');
      assert.equal((await value('.part:nth-of-type(2) textarea')).length, 9000);
    });

    await t.test('al azar: lo que se envía es siempre lo que se ve marcado', async () => {
      let state = 0;
      const random = () => { state = (state + 0x6d2b79f5) >>> 0; let x = Math.imul(state ^ (state >>> 15), 1 | state); x = (x + Math.imul(x ^ (x >>> 7), 61 | x)) ^ x; return ((x ^ (x >>> 14)) >>> 0) / 4294967296; };
      const pick = <T>(list: readonly T[]) => list[Math.floor(random() * list.length)];
      const some = <T>(list: readonly T[]) => list.filter(() => random() < 0.5);
      // Los nombres de la propuesta los pone bot-draft.ts; los del formulario, AgentEditor.svelte.
      const plugged = ['forja', 'avisos'].map((id) => ({ id, display_name: `Complemento ${id}` }));
      const offered = [...TOOL_CAPS, ...plugged.map(({ id }) => `plugin:${id}`)].filter((cap) => permissionInfo(cap, plugged));
      const CAPS: Record<string, string> = {
        ...Object.fromEntries(offered.map((cap) => [permissionInfo(cap, plugged)!.label, cap])),
        'Programar tareas': 'dev', 'Revisar PR': 'review', 'Usar skills': 'skills', 'Pedir secretos': 'secrets', 'Usar la bóveda de logins': 'vault',
        'Consultar notas locales': 'local_notes', 'Órdenes largas en segundo plano': 'background', 'Investigar en la web': 'web', 'Navegador aislado': 'browser',
      };
      const anyDraft = (name: string): BotDraft => {
        const skills = some(['informe-semanal', 'buscar-fuentes', 'hoja-de-ruta']);
        const caps = new Set([...(skills.length ? ['skills'] : []), ...some(some(offered)), ...some(plugged).map(({ id }) => `plugin:${id}`)]);
        return { ...DRAFT, name, skills, permissions: [...caps].map(need) };
      };
      /** Lo que se ve: dónde se está, qué está marcado y qué habilidades hay. */
      const seen = async () => {
        const view = await run<{ at: string; marked: string[]; all: string[]; implied: string[]; skills: string[] }>(`
          const at = document.querySelector('.proposal') ? 'proposal' : document.querySelector('#bot-phrase') ? 'start' : 'form';
          const boxes = at === 'proposal' ? [...document.querySelectorAll('.need')].map((n) => [n.querySelector('strong').firstChild.textContent, n.querySelector('input').checked, false])
            : [...document.querySelectorAll('.caps.grid .toggle')].map((n) => [n.querySelector('.pname').textContent, n.querySelector('input').checked, n.querySelector('input').disabled]);
          const hint = /Habilidades de tu propuesta: (.*?)\\. /.exec(document.querySelector('.form')?.textContent ?? '');
          return { at, all: boxes.filter(([, , fixed]) => !fixed).map(([name]) => name), marked: boxes.filter(([, on, fixed]) => on && !fixed).map(([name]) => name),
            implied: boxes.filter(([, , fixed]) => fixed).map(([name]) => name),
            skills: at === 'proposal' ? [...document.querySelectorAll('.skills strong')].map((n) => n.textContent) : hint ? hint[1].split(', ') : [] }`);
        for (const label of [...view.all, ...view.implied]) assert.ok(CAPS[label], `sin traducir: ${label}`);
        // Lo incluido en otro permiso sale marcado y fijo: puede enviarse o no.
        return { ...view, marked: view.marked.map((label) => CAPS[label]).sort(), implied: view.implied.map((label) => CAPS[label]) };
      };
      const toggle = (label: string) => run(`const box = [...document.querySelectorAll('.need, .caps.grid .toggle')].find((n) => (n.querySelector('.pname')?.textContent ?? n.querySelector('strong').firstChild.textContent) === arguments[0]); box.querySelector('input').click()`, label);

      // Con una sola semilla se escapan fallos: varias fijas, o la que se pida.
      const seeds = process.env.OMABOT_PHRASE_SEED ? [Number(process.env.OMABOT_PHRASE_SEED)] : [1605, 7, 42, 99];
      for (const seed of seeds) for (let round = 0; round < 10; round += 1) {
        if (!round) state = seed >>> 0;
        const trail: string[] = [];
        /** Lo que ha marcado la persona y sigue valiendo. */
        let mine = new Set<string>();
        let plugins = ['forja', 'avisos'];
        /** El nombre escrito en una plantilla. */
        let typed = '';
        try {
          await open();
          await run(`window.__phrase.broken(true)`);
          await propose(anyDraft('Uno'));
          for (let step = 0; step < 12; step += 1) {
            const view = await seen();
            const back = view.at === 'form';
            const action = pick(view.at === 'start' ? ['plantilla', 'pedir'] : back ? ['marcar', 'marcar', 'atrás', 'retirar'] : ['marcar', 'marcar', 'marcar', 'ajustar', 'ajustar', 'otra', 'deshacer', 'detalle', 'quitar', 'retirar', 'empezar']);
            trail.push(action);
            if (action === 'pedir') { await propose(anyDraft(`Paso ${step}`)); mine = new Set(); typed = ''; }
            else if (action === 'plantilla') {
              await click('Redactor');
              await has('Plantilla «Redactor»');
              // De plantilla a plantilla se conservan el nombre y los complementos; de una propuesta, nada.
              assert.equal(await value('input[maxlength="40"]'), typed, 'el nombre');
              typed = 'Pluma';
              await type('input[maxlength="40"]', typed);
              mine = new Set(['memory', ...[...mine].filter((cap) => cap.startsWith('plugin:'))]);
            } else if (action === 'marcar' && view.all.length) {
              const label = pick(view.all);
              trail.push(label);
              await toggle(label);
              if (view.marked.includes(CAPS[label])) mine.delete(CAPS[label]); else mine.add(CAPS[label]);
            } else if (action === 'ajustar' || action === 'otra') {
              const draft = anyDraft(`Paso ${step}`);
              await change(draft, action === 'otra' ? 'Proponme otro' : 'Cambiarlo');
              if (action === 'otra') mine = new Set();
              else mine = new Set([...mine].filter((cap) => draft.permissions.some((p) => p.capability === cap) && !(cap === 'skills' && draft.skills.some((skill) => !view.skills.includes(skill)))));
            } else if (action === 'deshacer') {
              if (!(await text()).includes('Volver a la propuesta anterior')) continue;
              await click('Volver a la propuesta anterior');
              const now = await seen();
              for (const cap of now.marked) assert.ok(mine.has(cap), `deshacer marca ${cap}`);
              if (now.skills.some((skill) => !view.skills.includes(skill))) assert.ok(!now.marked.includes('skills'), 'vuelve una habilidad sin marcarla');
              mine = new Set(now.marked);
            } else if (action === 'detalle') { await click('Ajustar en detalle'); await has('De tu frase'); }
            else if (action === 'atrás') {
              await click('Atrás');
              if ((await text()).includes('La propuesta no guarda')) await click('Atrás');
              const now = await seen();
              if (now.at === 'start') continue;
              for (const cap of now.marked) assert.ok(mine.has(cap), `atrás marca ${cap}`);
              mine = new Set(now.marked);
            } else if (action === 'quitar') { if (view.skills.length) await click(`Quitar la habilidad ${view.skills[0]}`); }
            else if (action === 'retirar') {
              plugins = some(['forja', 'avisos']);
              trail.push(plugins.join('+'));
              await run(`window.__phrase.plugins(arguments[0])`, plugins);
              // Si vuelve sin haberlo desmarcado, puede seguir marcado; lo que no puede es enviarse sin verse.
            } else if (action === 'empezar') { await click('Empezar de nuevo'); mine = new Set(); }

            const now = await seen();
            if (now.at === 'start') continue;
            for (const cap of now.marked) assert.ok(mine.has(cap), `marcado sin pulsarlo: ${cap}`);
            const sent = (await calls('create')).length;
            await click('Crear agente');
            await until(async () => (await calls('create')).length === sent + 1, 'enviado');
            await has('el daemon no ha podido guardarlo');
            assert.deepEqual((await calls('create'))[sent].spec.capabilities.filter((cap: string) => !now.implied.includes(cap)).sort(), now.marked, 'lo enviado es lo marcado a la vista');
          }
          const last = await seen();
          if (last.at === 'start') continue;
          await run(`window.__phrase.broken(false)`);
          await click('Crear agente');
          await until(async () => (await run<string[]>('return window.__phrase.team()')).length === 2, 'creado');
          await until(async () => !(await text()).includes('Creando…'), 'terminado');
          const expected = last.marked.includes('skills') && last.skills.length ? [last.skills] : [];
          assert.deepEqual((await calls('skills')).map((call) => call.skills), expected, 'habilidades');
        } catch (error) {
          throw new Error(`semilla ${seed}, vuelta ${round}: ${trail.join(' → ')}\n${(error as Error).message}`);
        }
      }
    });

    await t.test('cada fallo se dice, conserva la frase y ofrece plantillas parecidas', async () => {
      for (const [reason, words] of [['no_engine', 'Falta elegir qué IA lo propone'], ['engine_unavailable', 'La IA elegida no está disponible'], ['engine_changed', 'Ha cambiado la IA'],
        ['quota', 'Esa IA ha llegado a su límite'], ['timeout', 'Ha tardado demasiado'], ['malformed', 'La respuesta no se entiende'], ['failed', 'No ha salido']] as const) {
        await open();
        await ask('Que prepare los menús de la semana');
        await reply({ kind: 'failed', reason, detail: reason === 'engine_unavailable' ? 'Detalle <b>del daemon</b>.' : undefined });
        await has(words);
        await until(() => run(`return document.activeElement.classList.contains('failure')`), 'el foco va al aviso');
        assert.equal(await value('#bot-phrase'), 'Que prepare los menús de la semana');
        assert.match(await text('.near button'), /Organizador del hogar/);
        if (reason === 'quota') await shoot('cuota-1100');
      }
      await ask();
      await run(`window.__phrase.fail('sin conexión con omabotd')`);
      await has('Se ha perdido la respuesta');
      await ask();
      await click('Cancelar');
      await has('He parado la propuesta. Tu frase sigue aquí.');
      assert.equal(await focused(), 'bot-phrase');
      assert.equal((await calls('cancel')).length, 1);
      assert.equal((await run<string[]>(`return [...document.querySelectorAll('.near button')].map((b) => b.textContent)`)).length, 3);

      await click('Asistente personal');
      await has('Plantilla «Asistente personal»');
      await click('Atrás');
      await until(async () => await value('#bot-phrase') === PHRASE, 'la frase sigue al volver');
    });

    await t.test('sin IA elegida lo dice; salir a elegirla y volver no pierde nada', async () => {
      await open('aux=ninguno');
      await has('hace falta que elijas un modelo auxiliar');
      await type('#bot-phrase', PHRASE);
      await click('Proponme un agente');
      await until(async () => (await calls('draft')).length === 1, 'pedida');
      assert.equal((await calls('draft'))[0].expected_engine, '', 'no se llama a una IA que no se ha enseñado');
      await reply({ kind: 'failed', reason: 'no_engine' });
      await has('no he llamado a ninguna IA');
      await run(`window.__phrase.auxiliary('ollama:ficticio'); window.__phrase.mounted(false)`);
      await until(() => run(`return !document.querySelector('h1')`), 'fuera');
      await run(`window.__phrase.mounted(true)`);
      await has('Ollama · ficticio, en este equipo: no gasta dinero');
      assert.equal(await value('#bot-phrase'), PHRASE);
      await run(`window.__phrase.connected(false)`);
      await has('Sin conexión con omaBOT');
      assert.equal(await run(`return document.querySelector('.go .btn').disabled`), true);
      await open('aux=api');
      await has('que tu proveedor puede cobrarte');
      await type('#bot-phrase', 'a'.repeat(601));
      await has('Son 601 caracteres y caben 600');
    });

    await t.test('el nombre se comprueba, y un fallo al crear conserva la propuesta', async () => {
      await open('falla');
      await propose();
      for (const [name, words] of [['', 'Escribe un nombre'], ['@todos', 'ya sirve para llamar a todo el equipo'], ['tilo', 'Ya hay un bot que se llama Tilo'], ['Fa\u200bro', 'caracteres que no se ven']]) {
        await type('#bot-draft-name', name);
        await click('Crear agente');
        await has(words);
        assert.equal(await focused(), 'bot-draft-name');
      }
      assert.equal((await calls('create')).length, 0);
      await type('#bot-draft-name', 'Faro');
      await click('Crear agente');
      await has('el daemon no ha podido guardarlo');
      assert.equal(await value('#bot-draft-name'), 'Faro');
    });

    await t.test('se puede ajustar en detalle y volver', async () => {
      await open();
      await propose();
      await run(`document.querySelectorAll('.need input')[1].click()`);
      await click('Ajustar en detalle');
      await has('De tu frase');
      assert.deepEqual(await run(`return [...document.querySelectorAll('.caps.grid .toggle')].filter((l) => l.querySelector('input').checked).map((l) => l.querySelector('.pname').textContent)`), ['Usar skills']);
      await type('input[maxlength="40"]', 'Libreta');
      await click('Atrás');
      await until(async () => await value('#bot-draft-name') === 'Libreta', 'de vuelta');
      assert.deepEqual((await boxes()).map(([, on]) => on), [false, true]);
      await click('Empezar de nuevo');
      await until(async () => await value('#bot-phrase') === PHRASE, 'la frase sigue');
    });

    await t.test('con un omabotd anterior solo hay plantillas', async () => {
      await open('viejo');
      await has('Nuevo agente desde plantilla');
      assert.equal(await run(`return document.querySelector('#bot-phrase')`), null);
      assert.equal(await run(`return document.querySelectorAll('.tcard').length`), 7);
    });

    await t.test('se lee en todas las pieles y a 480 px, sin errores de accesibilidad ni movimiento de más', async () => {
      const axe = await readFile(new URL('../node_modules/axe-core/axe.min.js', import.meta.url), 'utf8');
      const check = async (what: string) => {
        await settled();
        await run(`${axe}; window.axe = axe`);
        const wrong = await command('POST', '/execute/async', { script: `const done = arguments[0]; axe.run(document.querySelector('.page'), { runOnly: ['wcag2a', 'wcag2aa'] }).then((r) => done(r.violations.map((v) => v.id + ' ' + v.nodes.map((n) => n.target.join() + ' ' + n.failureSummary).join(' | '))))`, args: [] });
        assert.deepEqual(wrong, [], what);
        await fits(what);
      };
      for (const [skin, width] of [['noche', 480], ['grafito', 1100], ['calido', 1100], ['claro', 1100], ['claro', 480]] as const) {
        const at = `${skin}-${width}`;
        await open(`skin=${skin}`, width);
        await has('gasta una consulta');
        await check(`inicio ${at}`);
        await shoot(`inicio-${at}`);
        await propose();
        await check(`propuesta ${at}`);
        await shoot(`propuesta-${at}`);
        await run(`document.querySelector('.needs').scrollIntoView({ block: 'center' })`);
        await shoot(`permisos-${at}`);
      }
      await open('', 480);
      await ask('Que prepare los menús de la semana');
      await reply({ kind: 'failed', reason: 'malformed' });
      await has('La respuesta no se entiende');
      await check('fallo 480');
      await shoot('fallo-480');

      await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
      await open();
      await ask();
      const still = await run<string>(`return document.querySelector('.stage svg').outerHTML`);
      await new Promise((resolve) => setTimeout(resolve, 1200));
      assert.equal(await run(`return document.querySelector('.stage svg').outerHTML`), still);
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
