// Bienvenida, Ajustes y Apariencia (#545) con la app real y un puente ficticio, solo con teclado.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('la entrada a la app se recorre con teclado: guía, búsqueda de ajustes y piel', { timeout: 120_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') { t.skip('El entorno bloquea el puerto local que necesita la prueba'); return; }
      throw error;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    const driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } }, driver);
    const created = await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1280,800'] } } } });
    session = created.sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const execute = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const key = (value: string) => command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }] });
    const TAB = '\uE004'; const ENTER = '\uE007'; const DOWN = '\uE015'; const RIGHT = '\uE014'; const ESCAPE = '\uE00C';
    const open = (query: string) => command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/entry-gallery.html?${query}` });
    const focused = () => execute(`return document.activeElement?.textContent.trim().replace(/\\s+/g, ' ') || document.activeElement?.value`);
    const tabTo = async (label: string) => {
      for (let i = 0; i < 30; i++) { await key(TAB); if (await focused() === label) return; }
      assert.fail(`Tab no llega a «${label}»`);
    };
    const type = async (text: string) => { for (const letter of text) await key(letter); };

    // Guía: elegir IA, volver atrás, elegir forma con las flechas y abrir el chat.
    await open('state=guia');
    await until(() => execute(`return document.activeElement?.id === 'guide-title' && document.body.innerText.includes('Usar esta IA')`));
    await tabTo('Usar esta IA'); await key(ENTER);
    await until(() => execute(`return document.querySelector('#guide-title').textContent.trim() === 'Prepara el acceso' && document.activeElement.id === 'guide-title'`));
    await tabTo('Elegir otra IA'); await key(ENTER);
    await until(() => execute(`return document.querySelector('#guide-title').textContent.includes('Con qué IA') && document.activeElement.id === 'guide-title'`));
    await tabTo('Usar esta IA'); await key(ENTER);
    await until(() => execute(`return document.querySelector('#guide-title').textContent.trim() === 'Prepara el acceso' && document.activeElement.id === 'guide-title'`));
    await tabTo('Siguiente'); await key(ENTER);
    await until(() => execute(`return !!document.querySelector('#guide-mascot') && document.activeElement.id === 'guide-title'`));
    // El nombre: vacío, sin el de serie a la vista. Intro lo confirma y la mascota lo celebra.
    assert.doesNotMatch(await execute(`return document.body.innerText`), /\bCoordi\b/, 'el nombre de serie se ve durante la guía');
    await key(TAB);
    assert.equal(await execute(`return document.activeElement.id + document.activeElement.value`), 'guide-name');
    const place = () => execute(`return document.querySelector('#guide-name').getBoundingClientRect().top`);
    const before = await place();
    await type('Ñandú 🦊');
    await key(ENTER);
    await until(() => execute(`return document.querySelector('.nameplate')?.textContent === 'Ñandú 🦊' && document.querySelector('.lead svg').getAttribute('aria-label').includes('celebrando')`));
    assert.equal(await execute(`return document.querySelector('#guide-title').textContent.trim()`), 'Prepara a Ñandú 🦊');
    assert.ok(Math.abs(await place() - before) < 2, 'al nombrarlo, el campo se mueve bajo el puntero');
    // «Otras ideas» cambia las cuatro; elegir una pone ese nombre y «Sorpréndeme», otro.
    const ideas = () => execute(`return [...document.querySelectorAll('.idea:not(.more)')].map((el) => el.textContent)`);
    const first: string[] = await ideas();
    await tabTo('Otras ideas'); await key(ENTER);
    const second: string[] = await ideas();
    assert.equal(new Set([...first, ...second]).size, 8, 'las ideas nuevas repiten alguna anterior');
    await execute(`document.querySelector('.idea').click()`);
    await until(() => execute(`return document.querySelector('.nameplate').textContent === ${JSON.stringify(second[0])}`));
    await execute(`document.querySelector('.name-row button').click()`);
    await until(() => execute(`return document.querySelector('.nameplate').textContent !== ${JSON.stringify(second[0])}`));
    const name = await execute(`return document.querySelector('#guide-name').value`);
    await key(TAB);
    assert.equal(await execute(`return document.activeElement.checked`), true, 'el grupo de formas empieza en la actual');
    await key(RIGHT);
    const shape = await execute(`return document.activeElement.value`);
    await key(TAB);
    assert.equal(await focused(), 'Abrir el chat', 'el grupo de formas es una sola parada');
    await key(ENTER);
    await until(() => execute(`return document.activeElement?.id === 'msg'`));
    const saved = await execute(`return window.__entry.calls.filter((c) => c.type === 'update_bot').map((c) => [c.mascot?.kind, c.name])`);
    assert.deepEqual(saved, [[shape, name]], 'se guarda una vez y con la forma y el nombre elegidos');
    await until(() => execute(`return ![...document.body.children].some((el) => el.classList.contains('cast'))`));

    // Guía ya guardada y cerrada en el paso del equipo: al volver atrás, lo que se cambie se guarda.
    const updates = () => execute(`return window.__entry.calls.filter((c) => c.type === 'update_bot')`);
    const back = async () => {
      await open('state=retomada');
      await until(() => execute(`return document.activeElement?.id === 'team-guide-title'`));
      await execute(`[...document.querySelectorAll('button')].find((el) => el.textContent.trim() === 'Atrás').click()`);
      await until(() => execute(`return document.querySelector('#guide-name')?.value === 'Coordi' && document.activeElement.id === 'guide-title'`));
    };
    const rename = (value: string) => execute(`const field = document.querySelector('#guide-name'); field.value = '${value}'; field.dispatchEvent(new Event('input', { bubbles: true }))`);
    const enterChat = () => execute(`document.querySelector('.open-chat').click()`);
    const inChat = () => until(() => execute(`return !document.querySelector('main.guide') && !!document.querySelector('#msg')`));
    await back();
    await rename('Bruma');
    await execute(`window.__entry.failures.push('omabotd no responde', 'ya existe: bot «Bruma»')`);
    for (const reason of [/No se han podido guardar/, /Ya hay un bot que se llama Bruma/]) {
      await enterChat();
      await until(async () => reason.test(await execute(`return document.querySelector('#guide-name-error')?.textContent ?? ''`)));
      assert.equal(await execute(`return document.activeElement.id + document.activeElement.value`), 'guide-nameBruma', 'sigue en el campo, con lo escrito');
    }
    await enterChat();
    await inChat();
    const last = (await updates()).at(-1);
    assert.deepEqual([last.id, last.name, last.engine, last.keep_mascot, last.capabilities], ['bot-coordi', 'Bruma', 'claude', true, ['coordination']]);
    assert.match(await execute(`return document.querySelector('.chat-area h1').textContent`), /^Bruma$/);
    // Solo la forma: el nombre y el motor siguen como estaban. Sin cambios, no se guarda nada.
    await back();
    await execute(`document.querySelector('#guide-mascot input[value="hoja"]').click()`);
    await enterChat();
    await inChat();
    assert.deepEqual((await updates()).map((c: any) => [c.name, c.engine, c.mascot.kind]), [['Coordi', 'claude', 'hoja']]);
    await back();
    await enterChat();
    await inChat();
    assert.deepEqual(await updates(), [], 'sin cambios, no se toca su ficha');
    // Otro motor elegido de forma expresa también se guarda.
    await back();
    await execute(`[...document.querySelectorAll('button')].find((el) => el.textContent.trim() === 'Elegir otra IA').click()`);
    await until(() => execute(`return document.querySelectorAll('.engine-card').length > 1`));
    await execute(`[...document.querySelectorAll('.engine-card')].find((el) => el.textContent.includes('OpenCode')).querySelector('.engine-action').click()`);
    await until(() => execute(`return [...document.querySelectorAll('button')].some((el) => el.textContent.trim() === 'Siguiente')`));
    await execute(`[...document.querySelectorAll('button')].find((el) => el.textContent.trim() === 'Siguiente').click()`);
    await until(() => execute(`return !!document.querySelector('.open-chat')`));
    await enterChat();
    await inChat();
    assert.deepEqual((await updates()).map((c: any) => [c.name, c.engine]), [['Coordi', 'opencode']]);
    // Elegido y cerrado sin guardar: al reabrir se ve ese y se guarda ese.
    await open('state=retomada&guia=sin-guardar');
    await until(() => execute(`return document.querySelector('.selected-engine')?.textContent.includes('OpenCode') && !!document.querySelector('.open-chat')`));
    await enterChat();
    await inChat();
    assert.deepEqual((await updates()).map((c: any) => c.engine), ['opencode']);
    // Cambiado en sus ajustes después de la guía: se ve el suyo y no se deshace.
    await open('state=retomada&guia=ajustes');
    await until(() => execute(`return document.activeElement?.id === 'team-guide-title'`));
    await execute(`[...document.querySelectorAll('button')].find((el) => el.textContent.trim() === 'Atrás').click()`);
    await until(() => execute(`return document.querySelector('.selected-engine')?.textContent.includes('Claude Code')`));
    await execute(`[...document.querySelectorAll('button')].find((el) => el.textContent.trim() === 'Siguiente')?.click()`);
    await until(() => execute(`return !!document.querySelector('.open-chat')`));
    await enterChat();
    await inChat();
    assert.deepEqual(await updates(), []);

    // Una IA elegida y sin guardar no deshace lo que se cambie después en los ajustes, ni con la guía
    // ya guardada ni en el primer arranque.
    const press = (label: string) => execute(`[...document.querySelectorAll('main.guide button')].find((el) => el.textContent.trim() === '${label}').click()`);
    const pickOpenCode = async () => {
      await until(() => execute(`return document.querySelectorAll('.engine-card').length > 1`));
      await execute(`[...document.querySelectorAll('.engine-card')].find((el) => el.textContent.includes('OpenCode')).querySelector('.engine-action').click()`);
      await until(() => execute(`return document.querySelector('.selected-engine')?.textContent.includes('OpenCode')`));
    };
    for (const first of [false, true]) {
      if (first) await open('state=guia&opencode');
      else { await back(); await press('Elegir otra IA'); }
      await pickOpenCode();
      await execute(`window.__entry.show({ kind: 'settings' })`);
      await until(() => execute(`return !document.querySelector('main.guide')`));
      await execute(`return window.__entry.edit({ engine: 'claude', model: 'modelo-grande' })`);
      await execute(`window.__entry.show({ kind: 'chat' })`);
      await until(() => execute(`return document.querySelector('.selected-engine')?.textContent.includes('Claude Code')`));
      if (!await execute(`return !!document.querySelector('.open-chat')`)) await press('Siguiente');
      await until(() => execute(`return !!document.querySelector('.open-chat')`));
      await rename('Bruma');
      await enterChat();
      await inChat();
      assert.deepEqual((await updates()).map((c: any) => [c.name, c.engine, c.model]), [['Bruma', 'claude', 'modelo-grande']]);
    }
    // Lo mismo si el cambio llega sin salir de la guía.
    await back();
    await press('Elegir otra IA');
    await pickOpenCode();
    await execute(`return window.__entry.edit({ model: 'modelo-rapido' })`);
    await until(() => execute(`return document.querySelector('.selected-engine')?.textContent.includes('Claude Code')`));
    // Al crear el equipo desde la forja, un guardado fallido se ve y no avanza; al repetir, sigue.
    await open('state=retomada&guia=forja');
    await until(() => execute(`return [...document.querySelectorAll('main.guide button')].some((el) => el.textContent.trim() === 'Crear mi primer equipo')`));
    await execute(`window.__entry.failures.push('omabotd no responde')`);
    await press('Crear mi primer equipo');
    await until(() => execute(`return [...document.querySelectorAll('main.guide [role=alert]')].some((el) => el.checkVisibility() && el.textContent.includes('No se han podido guardar los cambios'))`));
    const completed = () => execute(`return window.__entry.calls.filter((c) => c.type === 'completa').map((c) => [c.name, c.engine, c.team])`);
    assert.deepEqual(await completed(), []);
    await press('Crear mi primer equipo');
    await until(async () => (await completed()).length === 1);
    assert.deepEqual(await completed(), [['Coordi', 'opencode', true]]);
    // Un nombre que ya tenía no bloquea, aunque otro bot se llame casi igual.
    await open('state=retomada&guia=forja&gemelo');
    await until(() => execute(`return [...document.querySelectorAll('main.guide button')].some((el) => el.textContent.trim() === 'Crear mi primer equipo')`));
    await press('Crear mi primer equipo');
    await until(async () => (await completed()).length === 1);

    // Ajustes: la búsqueda explica el resultado, Intro lo abre y «volver» devuelve el foco a su fila.
    await open(`view=${encodeURIComponent('{"kind":"settings"}')}`);
    await until(() => execute(`return document.activeElement?.type === 'search'`));
    for (const alias of ['forja', 'forjas']) {
      await type(alias);
      await until(() => execute(`return [...document.querySelectorAll('button.row')].some((row) => row.innerText.includes('Complementos'))`));
      const visible = await execute(`return [...document.querySelectorAll('button.row')].find((row) => row.innerText.includes('Complementos')).innerText`);
      assert.match(visible, /GitHub.*Gitea.*Forgejo/);
      assert.doesNotMatch(visible, /forjas?/i);
      await key(ESCAPE);
      await until(() => execute(`return document.activeElement.value === ''`));
    }
    await type('emparejamiento');
    await until(() => execute(`return document.querySelector('.count')?.textContent === '1 ajuste coincide'`));
    assert.match(await execute(`return document.querySelector('button.row').innerText`), /Pasarelas/);
    await key(ESCAPE);
    await until(() => execute(`return document.activeElement.value === '' && !document.querySelector('.count')`));
    await type('SOUL.md');
    await until(() => execute(`return document.querySelector('button.row .found')?.innerText.includes('SOUL.md')`));
    await key(DOWN);
    const row = await execute(`return document.activeElement.dataset.id`);
    assert.equal(row, 'bot-coordi', 'flecha abajo pasa al primer resultado');
    await key(ENTER);
    await until(() => execute(`return !!document.querySelector('form.page')`));
    await execute(`document.querySelector('.back').focus()`);
    await key(ENTER);
    await until(() => execute(`return document.activeElement?.dataset.id === 'bot-coordi'`));

    // General: el resumen cuenta lo que hay y cada dato lleva a su sitio; si la lectura falla, no dice «nada pendiente».
    const general = (data: string) => open(`data=${data}&view=${encodeURIComponent('{"kind":"settings"}')}`);
    const summary = () => execute(`return document.querySelector('.summary')?.innerText.replace(/\\s+/g, ' ') ?? ''`);
    await general('lleno');
    await until(async () => /2 cosas pendientes/.test(await summary()));
    assert.match(await summary(), /omaBOT 0\.0\.0-prueba Conectado.*Claude Code.*4 bots · 1 trabajando.*¿Incluyo la lista de asistentes\?.*Error en una pasarela.*Sobre ti: 1 propuesta pendiente/);
    await execute(`[...document.querySelectorAll('.summary button')].find((b) => b.innerText.includes('Error en una pasarela')).focus()`);
    await key(ENTER);
    await until(() => execute(`return window.__entry.view().kind === 'gateways' && document.querySelectorAll('.service').length === 3`));
    // Pasarelas: cada servicio con su estado; las flechas cambian de servicio.
    await until(() => execute(`return document.querySelector('.services').innerText.replace(/\\s+/g, ' ').includes('Slack Parada')`));
    await execute(`document.querySelector('.service input:checked').focus()`);
    await key(RIGHT);
    await until(() => execute(`return document.querySelector('.gateway h3').textContent === 'Slack' && document.querySelector('.gateway [role=alert]').textContent.includes('rechaza el token')`));
    await general('error');
    await until(async () => /Conectado/.test(await summary()));
    assert.doesNotMatch(await summary(), /Nada pendiente/, 'una lectura fallida no es «nada pendiente»');

    // Editor: dice si falta algo por guardar.
    await general('lleno');
    await until(async () => /Conectado/.test(await summary()));
    await execute(`window.__entry.show({ kind: 'agent', botId: 'bot-writer' })`);
    await until(() => execute(`return document.querySelector('.saved')?.textContent.trim() === 'Todo guardado'`));
    await execute(`document.querySelector('form.page input[maxlength="40"]').focus()`);
    await type('X');
    await until(() => execute(`return document.querySelector('.saved').textContent.trim() === 'Tienes cambios sin guardar'`));

    // Apariencia: cada miniatura lleva los colores de su piel y las flechas la cambian.
    await execute(`window.__entry.show({ kind: 'appearance' })`);
    // Con la ficha a medias, salir se pregunta (#1668).
    await until(() => execute(`return !!document.querySelector('dialog.closing[open]')`));
    await execute(`[...document.querySelectorAll('dialog.closing[open] button')].find((el) => el.textContent.trim() === 'Salir sin guardar').click()`);
    await until(() => execute(`return document.querySelectorAll('.mini').length === 5`));
    const colors: string[] = await execute(`return [...document.querySelectorAll('.mini')].map((el) => getComputedStyle(el).backgroundColor)`);
    assert.equal(new Set(colors).size, 5, `las miniaturas no se distinguen: ${colors}`);
    const mascots = () => execute(`return [...document.querySelectorAll('.mini svg')].map((svg) => svg.outerHTML)`);
    const previews = await mascots();
    await execute(`document.querySelector('.skin input:checked').focus()`);
    await key(RIGHT);
    await until(() => execute(`return document.documentElement.dataset.skin === 'grafito' && localStorage.getItem('omabot.skin') === 'grafito'`));
    await until(() => execute(`return getComputedStyle(document.body).backgroundColor === '${colors[1]}'`));
    assert.deepEqual(await execute(`return [...document.querySelectorAll('.mini')].map((el) => getComputedStyle(el).backgroundColor)`), colors, 'cambiar de piel no cambia las miniaturas');
    assert.deepEqual(await mascots(), previews, 'las mascotas de las miniaturas conservan su propia paleta');
    for (const width of [480, 1280]) {
      await command('POST', '/window/rect', { width, height: 800 });
      assert.equal(new Set(await execute(`return [...document.querySelectorAll('.mini')].map((el) => getComputedStyle(el).backgroundColor)`)).size, 5, `miniaturas a ${width} px`);
      for (const [skin, expected] of [['negro', 'rgb(0, 0, 0)'], ['blanco', 'rgb(255, 255, 255)']]) {
        const previous = skin === 'negro' ? 'calido' : 'negro';
        await execute(`document.querySelector('.skin input[value="${previous}"]').focus()`);
        await key(RIGHT);
        await until(() => execute(`return document.documentElement.dataset.skin === '${skin}' && getComputedStyle(document.body).backgroundColor === '${expected}'`));
        assert.equal(await execute(`return document.activeElement?.value`), skin);
        assert.equal(await execute(`return localStorage.getItem('omabot.skin')`), skin);
        assert.deepEqual(await mascots(), previews, 'la selección no altera las mascotas de las miniaturas');
        assert.equal(await execute(`return document.documentElement.scrollWidth <= document.documentElement.clientWidth`), true);
        assert.equal(await execute(`const grid = document.querySelector('.skins'); return grid.scrollWidth <= grid.clientWidth && [...grid.querySelectorAll('.mini')].every((el) => el.getBoundingClientRect().right <= innerWidth)`), true);
        await open('state=equipo&restaurar');
        await until(() => execute(`return window.__entry?.view().kind === 'chat' && !!document.querySelector('.chat-area main')`));
        assert.equal(await execute(`return document.documentElement.dataset.skin`), skin);
        if (width === 480) {
          await until(() => execute(`return !!document.querySelector('.nav-toggle')`));
          await execute(`document.querySelector('.nav-toggle').click()`);
          await until(() => execute(`return document.querySelector('.nav-toggle').getAttribute('aria-expanded') === 'true'`));
        }
        assert.deepEqual(await execute(`return ['.rail', '.column', '.chat-area main'].map((selector) => getComputedStyle(document.querySelector(selector)).backgroundColor)`), [expected, expected, expected]);
        if (width === 480) {
          await execute(`document.querySelector('.nav-toggle').click()`);
          await until(() => execute(`return document.querySelector('.nav-toggle').getAttribute('aria-expanded') === 'false'`));
        }
        await execute(`document.querySelector('#right-panel-toggle')?.click()`);
        await until(() => execute(`return !!document.querySelector('#right-panel')`));
        assert.equal(await execute(`return getComputedStyle(document.querySelector('#right-panel')).backgroundColor`), expected);
        await execute(`window.__entry.show({ kind: 'appearance' })`);
        await until(() => execute(`return document.querySelector('.skin input:checked')?.value === '${skin}'`));
      }
    }
    // Omarchy disponible pero sin seleccionar usa una muestra oscura de reserva, incluso en Blanco.
    await open('state=equipo&skin=blanco&omarchy&mascota-blanca');
    await until(() => execute(`return !!window.__entry`));
    await execute(`window.__entry.show({ kind: 'appearance' })`);
    await until(() => execute(`return !!document.querySelector('[data-option="omarchy"] .mini svg .eyes path')`));
    const unknownPreview = () => execute(`const mini = document.querySelector('[data-option="omarchy"] .mini'); return [getComputedStyle(mini.querySelector('.m-side')).backgroundColor, mini.querySelector('svg .eyes path').getAttribute('stroke')]`);
    assert.deepEqual(await unknownPreview(), ['rgb(23, 24, 34)', '#e9e7f2']);
    await execute(`document.querySelector('.skin input[value="negro"]').click()`);
    await until(() => execute(`return document.documentElement.dataset.skin === 'negro'`));
    assert.deepEqual(await unknownPreview(), ['rgb(23, 24, 34)', '#e9e7f2']);
  } finally {
    if (session && driver?.exitCode === null) {
      try { const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7); if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' }); } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer(); await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const address = server.address() as { port: number }; await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve())); return address.port;
}
async function until<T>(probe: () => Promise<T | false | null>, process?: ReturnType<typeof spawn>): Promise<T> {
  const deadline = Date.now() + 15_000; let lastError: unknown;
  while (Date.now() < deadline) {
    if (process?.exitCode !== null && process?.exitCode !== undefined) throw new Error(`ChromeDriver terminó (${process.exitCode})`);
    try { const result = await probe(); if (result !== false && result !== null) return result as T; } catch (error) { lastError = error; }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`Se agotó la espera${lastError ? `: ${lastError}` : ''}`);
}
