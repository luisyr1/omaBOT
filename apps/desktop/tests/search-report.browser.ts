// Evaluar informes de búsqueda (#920) con el componente real y puente falso: archivos, intercambio,
// teclado, respuestas tardías, límites y 480 px. Sin red, sin daemon y con datos ficticios.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer as createNetServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const TAB = String.fromCharCode(0xe004);
const ENTER = String.fromCharCode(0xe007);
const SPACE = ' ';
const BOM = String.fromCharCode(0xfeff);
const HEAD = 'consulta,página,clics,impresiones\n';
const BEFORE = `${HEAD}botas de montaña,https://tienda.example/a,20,500\n`;
const NOW = `${HEAD}botas de montaña,https://tienda.example/a,9,500\n`;

test('SearchReportReview: compara dos periodos y lo explica, con teclado y a 480 px, sin guardar nada', { timeout: 120_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const dir = mkdtempSync(join(tmpdir(), 'ob-busqueda-'));
  const file = (name: string, content: string | Buffer) => { const path = join(dir, name); writeFileSync(path, content); return path; };
  const october = file('octubre.csv', Buffer.from(BEFORE, 'latin1')); // Windows-1252, como Excel en español.
  const november = file('noviembre.csv', BOM + NOW);
  const big = file('grande.csv', `${HEAD}${'a'.repeat(513 * 1024)}`);
  const half = [1, 2].map((n) => file(`mitad-${n}.csv`, `${HEAD}${String(n).repeat(300 * 1024)}`));
  const utf16 = file('unicode.csv', Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(NOW, 'utf16le')]));
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, logLevel: 'error', optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  let driverPort = 0;
  const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
    const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
    const result = await response.json() as { value?: any };
    if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
    return result.value;
  };
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
      t.skip('El entorno bloquea el puerto local que necesita la prueba');
      return;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } });
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage'] } } } })).sessionId;
    const run = (script: string) => wd('POST', `/session/${session}/execute/sync`, { script, args: [] });
    const key = (value: string) => wd('POST', `/session/${session}/actions`, { actions: [{ type: 'key', id: 'k', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }] });
    const upload = async (period: 'previous' | 'current', path: string) => {
      const found = await wd('POST', `/session/${session}/element`, { using: 'css selector', value: `#search-${period}-file` });
      await wd('POST', `/session/${session}/element/${found[ELEMENT]}/value`, { text: path });
    };
    const text = (selector: string): Promise<string> => run(`return (document.querySelector(${JSON.stringify(selector)})?.textContent ?? '').replace(/\\s+/g, ' ').trim()`);
    const names = () => run('return [...document.querySelectorAll(".slot")].map((slot) => slot.querySelector(".name")?.textContent ?? null)');
    const press = (label: string) => run(`[...document.querySelectorAll('.search-report button')].find((b) => (b.getAttribute('aria-label') ?? b.textContent.trim()).startsWith(${JSON.stringify(label)})).click()`);
    const requests = () => run('return window.__searchTest.requests');
    const alert = (pattern: RegExp) => until(async () => pattern.test(await text('.search-report [role=alert]')));
    const status = (pattern: RegExp) => until(async () => pattern.test(await text('.search-report [role=status]')));
    const focused = () => run('return document.activeElement.id || document.activeElement.getAttribute("aria-label") || document.activeElement.textContent.trim()');
    const fits = () => run(`return document.documentElement.scrollWidth <= innerWidth && [...document.querySelectorAll('.search-report *')]
      .filter((el) => !el.closest('.sr, .head') && el.getBoundingClientRect().right > innerWidth + 1).length === 0`);
    const rows = () => run('return [...document.querySelectorAll(".row:not(.head) .query")].map((el) => el.textContent)');

    await wd('POST', `/session/${session}/goog/cdp/execute`, { cmd: 'Emulation.setDeviceMetricsOverride', params: { width: 480, height: 800, deviceScaleFactor: 1, mobile: false } });
    await wd('POST', `/session/${session}/url`, { url: `http://127.0.0.1:${appPort}/tests/fixtures/search-report.html` });
    await until(async () => (await focused()) === 'search-report-heading');
    assert.equal(await fits(), true, 'vacía, cabe a 480 px');

    // Sin archivos no se pide nada: dice cuál falta y lleva a él.
    await press('Comparar');
    await alert(/^Falta el archivo del periodo anterior\.$/);
    assert.equal(await focused(), 'search-previous-file');

    // Lo que no se puede leer se dice antes de enviar.
    await upload('previous', big);
    await alert(/«grande\.csv» ocupa .* y el máximo es 512 KiB entre los dos/);
    await upload('previous', utf16);
    await alert(/«unicode\.csv» está en un formato de Excel .*CSV UTF-8/);
    assert.deepEqual(await names(), [null, null]);
    await upload('previous', half[0]);
    await upload('current', half[1]);
    await alert(/^Los dos archivos juntos ocupan 600,\d KiB y el máximo es 512 KiB/);
    await press('Comparar');
    assert.deepEqual(await requests(), [], 'lo que no cabe no llega al daemon');
    await press('Empezar de cero');
    await until(async () => (await focused()) === 'search-report-heading');

    // Cada archivo en su hueco, puestos al revés; se intercambian con el teclado.
    await upload('previous', november);
    await status(/Cargado en «Periodo anterior»\. Falta el otro periodo/);
    await upload('current', october);
    await status(/Ya están los dos archivos/);
    assert.match(await text('.slot.full'), /noviembre\.csv 0,1 KiB/);
    await run('document.querySelector(".swap").focus()');
    await key(SPACE);
    assert.deepEqual(await names(), ['octubre.csv', 'noviembre.csv']);
    assert.match(await text('.slot.full'), /formato antiguo de Excel/, 'el aviso de lectura va con su archivo');
    await status(/Anterior: octubre\.csv\. Actual: noviembre\.csv/);

    // Un umbral que no vale se marca en su campo.
    const threshold = (id: string, value: string) => run(`const i = document.querySelector('${id}'); i.value = '${value}'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
    await threshold('#search-report-volume', '');
    await press('Comparar');
    await alert(/Revisa el número de «Se ve mucho»/);
    assert.equal(await focused(), 'search-report-volume');
    assert.equal(await run('return document.activeElement.getAttribute("aria-invalid")'), 'true');
    await threshold('#search-report-volume', '800');

    // De los umbrales al resultado, solo con el teclado.
    await run('document.querySelector("#search-report-small").focus()');
    await key(TAB);
    assert.equal(await focused(), 'Comparar');
    await key(ENTER);
    await until(async () => (await focused()) === 'search-report-result-heading');
    assert.deepEqual(await requests(), [{
      previous: { name: 'octubre.csv', csv: BEFORE }, current: { name: 'noviembre.csv', csv: BOM + NOW }, smallSample: 100, volume: 800,
    }], 'va una vez, con las tildes bien leídas y cada periodo en su sitio');
    assert.match(await text('.cards'), /2 pierden clics .* 2 se ven mucho y se pulsan poco .* 1 búsqueda con páginas que compiten/);
    assert.match(await text('.notes'), /En Tableta · España no se ha podido mirar/);
    assert.equal(await fits(), true, 'el resultado cabe a 480 px');
    assert.doesNotMatch(await text('.search-report'), /CTR|NaN|null|undefined/);

    // Empieza por lo que hay que revisar; la tarjeta filtra y lleva a la lista.
    assert.deepEqual(await rows(), ['zapatillas de correr', 'regalos originales', 'botas de montaña']);
    await run('document.querySelector(".card.decline").focus()');
    await key(ENTER);
    await until(async () => (await focused()) === 'search-report-list');
    assert.deepEqual(await rows(), ['zapatillas de correr', 'botas de montaña']);
    await press('Todas');
    assert.equal((await rows()).length, 10);
    await run('const s = document.querySelector("#search-report-order"); s.value = "query"; s.dispatchEvent(new Event("change", { bubbles: true }))');
    assert.equal((await rows())[0], 'bastones');
    const line = (query: string) => run(`return [...document.querySelectorAll('.row')].find((r) => r.querySelector('.query')?.textContent === '${query}').textContent.replace(/\\s+/g, ' ')`);
    assert.match(await line('plantillas'), /Antes: sin dato → Ahora: 6 no se puede comparar/);
    assert.match(await line('calcetines térmicos'), /Solo sale ahora\..*Antes: no aparece → Ahora: 12/);
    assert.deepEqual(await run('return [document.querySelectorAll("[role=table] [role=row]").length, document.querySelectorAll("[role=columnheader]").length]'), [11, 4]);
    assert.match(await text('.competition'), /botas de montaña .*\/montana\/botas.*\/blog\/elegir-botas Móvil · España, Ordenador · España/);

    // Más de 500: se dice cuántas hay y cuáles se ven.
    await run('window.__searchTest.use("many")');
    await press('Comparar');
    await until(async () => /Hay 1\.240 combinaciones .* salen 500: están todas las que conviene revisar/.test(await text('.notes')));
    assert.equal((await rows()).length, 3);
    assert.equal(await run('return document.querySelectorAll(".competition > li").length'), 5);
    await press('Ver las 8');
    assert.equal(await run('return document.querySelectorAll(".competition > li").length'), 8);

    // Respuestas tardías: la de unos datos que ya cambiaron no se enseña, aunque llegue la última.
    await run('window.__searchTest.hold(true)');
    await press('Comparar');
    await until(async () => (await requests()).length === 3);
    assert.equal(await run('return document.querySelector(".btn.primary").getAttribute("aria-busy")'), 'true');
    await press('Comparando');
    assert.equal((await requests()).length, 3, 'pulsar dos veces no pide dos');
    await press('Intercambiar');
    await status(/Intercambiados/);
    await run('window.__searchTest.use("plain")');
    await press('Comparar');
    await until(async () => (await requests()).length === 4);
    await run('window.__searchTest.release()');
    await new Promise((resolve) => setTimeout(resolve, 150));
    assert.equal(await run('return !!document.querySelector(".result")'), false, 'llega la vieja y no se enseña');
    assert.equal(await run('return document.querySelector(".btn.primary").getAttribute("aria-busy")'), 'true', 'la nueva sigue en curso');
    await run('window.__searchTest.hold(false); window.__searchTest.release()');
    await until(() => run('return !!document.querySelector(".result")'));
    assert.deepEqual(await rows(), ['mochila ligera', 'calcetines térmicos'], 'sin nada que revisar, se ven todas');

    // La descarga normal de Search Console: solo búsquedas o solo páginas. La competencia no se sabe, y no es «0».
    const wrong = () => run('return [...document.querySelectorAll(".slot")].map((slot) => slot.classList.contains("wrong") && slot.querySelector("input").getAttribute("aria-invalid") === "true")');
    const columns = () => run('return [...document.querySelectorAll("[role=columnheader]")][0].textContent');
    for (const [name, title, first] of [['queries', 'Búsqueda', 'zapatillas de correr'], ['pages', 'Página', 'https://tienda.example/correr']] as const) {
      await run(`window.__searchTest.use("${name}")`);
      await press('Comparar');
      await until(async () => await run('return !!document.querySelector(".row.head")') && (await columns()) === title);
      assert.equal((await rows())[0], first);
      assert.equal(await run('return document.querySelectorAll(".row .address").length'), 0, 'una sola cosa por fila');
      assert.equal(await run('return document.querySelector(".card.compete").disabled'), true);
      assert.match(await text('.card.compete'), /^— páginas que compiten Con este archivo no se puede saber/);
      assert.match(await text('.search-report [role=status]'), /no se puede saber si varias páginas tuyas compiten/);
      assert.equal(await fits(), true, `${name}, cabe a 480 px`);
      assert.doesNotMatch(await text('.search-report'), /null|undefined/);
    }

    // Rechazos del daemon: se entienden, se ve en qué archivo y no queda resultado viejo.
    await run('window.__searchTest.fail("Los dos archivos deben traer lo mismo: el archivo anterior «noviembre.csv» trae búsquedas y el archivo actual «octubre.csv» trae páginas")');
    await press('Comparar');
    await alert(/^El archivo del periodo anterior trae búsquedas y el del actual, páginas: así no se pueden comparar/);
    assert.deepEqual(await wrong(), [true, true]);
    await run('window.__searchTest.fail("Archivo anterior «noviembre.csv», fila 7: «clics» no es entero no negativo válido")');
    await press('Comparar');
    await alert(/^En el archivo del periodo anterior \(«noviembre\.csv»\), fila 7, «clics» no es un número entero/);
    assert.deepEqual(await wrong(), [true, false]);
    assert.match(await text('.slot.wrong'), /Aquí está el problema/);
    assert.equal(await run('return !!document.querySelector(".result")'), false);
    await press('Intercambiar');
    assert.deepEqual(await wrong(), [false, false], 'al cambiar los datos se retira la marca');
    await press('Intercambiar');
    await press('Quitar noviembre.csv');
    await until(async () => (await focused()) === 'search-previous-file');
    assert.deepEqual(await names(), [null, 'octubre.csv']);

    assert.equal(await run('return localStorage.length + sessionStorage.length + window.__searchTest.sent.length'), 0, 'nada se guarda ni va al chat');
    await press('Cerrar');
    await until(() => run('return !!document.querySelector("#search-closed")'));
  } finally {
    if (session) await wd('DELETE', `/session/${session}`).catch(() => {});
    driver?.kill('SIGTERM');
    await vite.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const { port } = server.address() as { port: number };
  await new Promise((resolve) => server.close(resolve));
  return port;
}

async function until(probe: () => Promise<unknown>): Promise<void> {
  const deadline = Date.now() + 12_000;
  while (Date.now() < deadline) {
    if (await probe()) return;
    await new Promise((resolve) => setTimeout(resolve, 40));
  }
  throw new Error('Se agotó la espera');
}
