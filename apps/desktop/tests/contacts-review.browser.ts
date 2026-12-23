// Revisión de contactos CSV con el componente real y puente fake: archivo, teclado a 480 px,
// filtros y exportación de aptos, sin red, sin daemon y con datos ficticios.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer as createNetServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
// Teclas de WebDriver, con su código para que no queden caracteres invisibles en el fuente.
const TAB = String.fromCharCode(0xe004);
const ENTER = String.fromCharCode(0xe007);
const DOWN = String.fromCharCode(0xe015);
const CSV = 'Correo,Nombre,Empresa,Baja,Permiso\n'
  + 'ana@example.com,Ana,Sur,no,si\n'
  + 'ana@example.com,Ana,Sur,no,si\n'
  + 'leo@example.com,Leo,Norte,no,si\n'
  + 'leo@example.com,Leonardo,Norte,no,si\n'
  + 'mar@example.com,Mar,Este,si,si\n';

test('ContactsReview: carga, revisa con teclado a 480 px, filtra y exporta solo los aptos sin guardar nada', { timeout: 120_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  const dir = mkdtempSync(join(tmpdir(), 'ob-contactos-'));
  const file = join(dir, 'contactos ficticios.csv');
  writeFileSync(file, CSV);
  const big = join(dir, 'grande.csv');
  writeFileSync(big, `Correo\n${'a'.repeat(300 * 1024 - 7)}`);
  // Como lo guarda Excel en español: Windows-1252, con la «ñ» en un solo byte.
  const ansi = join(dir, 'excel.csv');
  writeFileSync(ansi, Buffer.from('Correo,Nombre\nana@example.com,Muñoz\n', 'latin1'));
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
    const find = async (selector: string) => (await command('POST', '/element', { using: 'css selector', value: selector }))[ELEMENT] as string;
    const key = (value: string) => command('POST', '/actions', {
      actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }],
    });
    const active = () => execute('return document.activeElement.id || document.activeElement.textContent.trim()');
    const text = (selector: string) => execute(`return document.querySelector(${JSON.stringify(selector)})?.textContent ?? ""`);
    const bodyRows = () => execute('return [...document.querySelectorAll(".contacts .people > li")].map(li => li.querySelector("[data-row]").dataset.row)');
    const fits = () => execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth');
    const paste = (value: string) => execute(`const area=document.querySelector('#contacts-csv');
      area.value=${JSON.stringify(value)}; area.dispatchEvent(new Event('input',{bubbles:true}))`);
    const press = (label: string) => execute(`[...document.querySelectorAll(".contacts button")].find(b => b.textContent.trim() === ${JSON.stringify(label)}).click()`);

    // Todo el recorrido se hace en una vista estrecha, de 480 px.
    await command('POST', '/window/rect', { width: 480, height: 800 });
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/contacts-review.html` });
    await until(() => execute('return !!document.querySelector("#contacts-review-heading")'));
    await execute('localStorage.clear(); sessionStorage.clear()');
    assert.ok((await execute('return window.innerWidth')) <= 480, 'la ventana es de 480 px como mucho');

    await until(async () => (await active()) === 'contacts-review-heading');
    assert.deepEqual(await execute(`return [
      document.querySelector('#contacts-file').labels[0].textContent.trim(),
      document.querySelector('#contacts-csv').labels[0].textContent.trim(),
    ]`), ['Archivo CSV', 'O pega aquí el CSV'], 'los campos tienen etiquetas visibles');
    assert.equal(await fits(), true, 'la pantalla vacía no desborda a 480 px');

    // Sin CSV, avisa sin llamar al daemon.
    await press('Revisar contactos');
    await until(async () => /Carga un archivo CSV/.test(await text('.contacts [role=alert]')));
    assert.equal(await execute('return window.__contactsReviewTest.requests.length'), 0);

    // Más de 256 KiB pegados: aviso con tamaño y máximo antes de enviar, y no se envía.
    await paste(`Correo\n${'a'.repeat(270000)}`);
    await until(async () => /ocupa 263,7 KiB y el máximo es 256 KiB.*Divide el archivo/.test(await text('.contacts [role=alert]')));
    await press('Revisar contactos');
    await until(async () => /ocupa 263,7 KiB/.test(await text('.contacts [role=alert]')));
    assert.equal(await execute('return window.__contactsReviewTest.requests.length'), 0, 'un CSV demasiado grande no llega al daemon');

    // Un archivo demasiado grande ni se lee: el aviso sale por su tamaño.
    const input = await find('#contacts-file');
    await command('POST', `/element/${input}/value`, { text: big });
    await until(async () => /ocupa 300 KiB y el máximo es 256 KiB/.test(await text('.contacts [role=alert]')));
    assert.equal(await execute('return document.querySelector("#contacts-csv").value'), '', 'su contenido no pasa al cuadro de texto');
    assert.equal(await execute('return window.__contactsReviewTest.requests.length'), 0);

    // Un CSV de Excel en Windows-1252: se lee bien y se avisa de la codificación.
    await command('POST', `/element/${input}/value`, { text: ansi });
    await until(async () => (await execute('return document.querySelector("#contacts-csv").value')).includes('Muñoz'));
    assert.match(await text('.contacts [role=status]'), /no estaba en UTF-8.*Windows-1252/s);

    // Archivo local en UTF-8: su contenido pasa al cuadro de texto para revisarlo.
    await command('POST', `/element/${input}/value`, { text: file });
    await until(() => execute(`return document.querySelector('#contacts-csv').value === ${JSON.stringify(CSV)}`));
    assert.match(await text('.contacts [role=status]'), /Archivo cargado/);

    // Con teclado: del cuadro de texto, Tab al botón e Intro.
    await execute('document.querySelector("#contacts-csv").focus()');
    await key(TAB);
    assert.equal(await active(), 'Revisar contactos');
    await key(ENTER);
    await until(async () => (await active()) === 'contacts-result-heading');
    assert.deepEqual(await execute('return window.__contactsReviewTest.requests'), [CSV], 'el CSV va al daemon una vez y tal cual');
    assert.match(await text('.contacts [role=status]'), /Revisadas 5 filas: 3 contactos únicos, 1 fila duplicada, 2 filas dudosas, 1 fila excluida y 2 contactos aptos\./);
    assert.match(await text('.contacts .totals'), /Contactos únicos\s*3.*Filas duplicadas\s*1.*Filas dudosas\s*2.*Filas excluidas\s*1.*Contactos aptos\s*2/s);
    assert.deepEqual(await bodyRows(), ['2', '3', '4', '5', '6']);
    assert.match(await text('.contacts .people'), /Leonardo.*leo@example\.com/s, 'para corregir hay que ver de quién es cada fila');
    assert.equal(await fits(), true, 'el resultado no desborda a 480 px');
    assert.equal(await execute(`const view = document.querySelector('#vista'); return view.scrollWidth <= view.clientWidth`), true, 'nada se sale por el lado');
    assert.equal(await execute(`return document.getElementById(document.querySelector('.contacts .people').getAttribute('aria-labelledby')).textContent.trim()`),
      'Filas del CSV (5)', 'la lista tiene nombre');

    // Filtros con teclado: la lista de opciones se recorre con flechas.
    await execute('document.querySelector("#contacts-filter").focus()');
    await key(DOWN); // «Excluidas».
    await until(async () => JSON.stringify(await bodyRows()) === '["6"]');
    assert.match(await text('.contacts .people'), /Consta una baja.*Excluida/s, 'la fila excluida lleva su motivo');
    await key(DOWN); // «Dudosas».
    await until(async () => JSON.stringify(await bodyRows()) === '["4","5"]');
    assert.match(await text('.contacts .people'), /Coincidencia dudosa.*revísalas/s);
    await key(DOWN); // «Duplicadas».
    await until(async () => JSON.stringify(await bodyRows()) === '["3"]');
    await key(TAB);
    assert.equal(await active(), 'contacts-sort', 'Tab lleva a cómo se ordena');
    await key(TAB);
    assert.equal(await execute('return document.activeElement.dataset.row'), '3', 'y después a corregir la primera fila');

    // Exportar solo los aptos: el archivo es el que devuelve el daemon y no sale nada.
    await execute('[...document.querySelectorAll(".contacts button")].find(b => b.textContent.includes("Exportar solo los aptos (2)")).focus()');
    await key(ENTER);
    await until(() => execute('return window.__contactsReviewTest.downloads.length === 1'));
    const [download] = await execute('return window.__contactsReviewTest.downloads');
    assert.equal(download.name, 'contactos-ficticios-aptos.csv');
    assert.ok(download.text.includes('ana@example.com') && download.text.includes('leo@example.com'));
    assert.ok(!download.text.includes('mar@example.com'), 'la fila con baja no se exporta');
    assert.match(await text('.contacts [role=status]'), /con 2 contactos aptos\. No se ha enviado nada/);

    // Editar mientras se revisa: la respuesta que llega después es del CSV anterior y se descarta.
    await execute('window.__contactsReviewTest.holdNext()');
    await press('Revisar contactos');
    await until(() => execute('return window.__contactsReviewTest.requests.length === 2'));
    await paste(`${CSV}nuevo@example.com,Nuevo,Oeste,no,si\n`);
    assert.match(await text('.contacts [role=status]'), /mientras se revisaba: esa revisión se descartará/);
    await execute('window.__contactsReviewTest.release()');
    await until(async () => !(await execute('return document.querySelector(".contacts button[aria-busy=true]")')));
    assert.equal(await execute('return !!document.querySelector(".contacts .result")'), false, 'no se muestra el resultado del CSV anterior');
    assert.match(await text('.contacts [role=status]'), /Vuelve a pulsar «Revisar contactos»/);

    // Un CSV que el daemon rechaza: se avisa y no queda resultado viejo.
    await paste('roto');
    await press('Revisar contactos');
    await until(async () => /No se ha podido revisar el CSV/.test(await text('.contacts [role=alert]')));

    // Borrar: el foco vuelve al título y el cuadro queda vacío.
    await execute('[...document.querySelectorAll(".contacts button")].find(b => b.textContent.trim() === "Borrar CSV").focus()');
    await key(ENTER);
    await until(async () => (await active()) === 'contacts-review-heading');
    assert.equal(await execute('return document.querySelector("#contacts-csv").value'), '');
    assert.equal(await execute('return document.querySelector("#contacts-file").value'), '', 'tampoco queda el archivo elegido');
    assert.equal(await fits(), true, 'la pantalla sigue sin desbordar a 480 px');

    assert.equal(await execute('return localStorage.length + sessionStorage.length'), 0, 'el CSV no se guarda en el navegador');
    assert.equal(await execute('return window.__contactsReviewTest.sent.length'), 0, 'nada va al chat');

    await execute('[...document.querySelectorAll(".contacts button")].find(b => b.textContent.includes("Cerrar revisión de contactos")).click()');
    await until(() => execute('return !!document.querySelector("#contacts-closed")'));
  } finally {
    if (session && driver?.exitCode === null) {
      try { const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7); if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' }); } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await vite.close();
    rmSync(dir, { recursive: true, force: true });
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
