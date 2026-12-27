// Revisión de hoja con el componente real y puente fake, sin red ni datos reales.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';

test('SpreadsheetDraft: edita, comenta, recupera y envía al canal actual; fórmulas requieren opt-in', { timeout: 120_000 }, async (t) => {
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
    const find = async (selector: string) => (await command('POST', '/element', { using: 'css selector', value: selector }))[ELEMENT] as string;
    const key = async (value: string) => command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }] });
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/spreadsheet-draft.html?two-columns` });
    await until(() => execute('return !!document.querySelector("#cell-1-1")'));

    await execute("const proposal=document.querySelector('#sheet-proposal'); proposal.value='No, lo tengo'; proposal.dispatchEvent(new Event('input',{bubbles:true})); [...document.querySelectorAll('button')].find((button)=>button.textContent.trim()==='Revisar propuesta').click()");
    assert.equal(await execute('return document.querySelector("#sheet-proposal").value'), 'No, lo tengo', 'la frase exacta se conserva con una hoja de dos columnas y dos filas');
    assert.match(await execute('return document.body.textContent'), /No se pudo leer una tabla con 2 columnas/);
    assert.equal(await execute('return document.querySelectorAll("[data-change]").length'), 0, 'la frase exacta no crea propuestas');

    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/spreadsheet-draft.html` });
    await until(() => execute('return !!document.querySelector("#cell-1-2")'));

    const pasted = 'Concepto,Coste,Total\nServicio,12,=B2*2';
    await execute(`const proposal=document.querySelector('#sheet-proposal'); proposal.value=${JSON.stringify(pasted)}; proposal.dispatchEvent(new Event('input',{bubbles:true}))`);
    await execute("const cell=document.querySelector('#cell-1-1'); cell.value='11'; cell.dispatchEvent(new Event('input',{bubbles:true}))");
    assert.equal(await execute('return document.querySelector("#sheet-proposal").value'), pasted, 'editar una celda conserva la tabla pegada');
    await execute("[...document.querySelectorAll('button')].find((button)=>button.textContent.trim()==='Revisar propuesta').click()");
    await until(() => execute('return document.querySelectorAll("[data-change]").length === 1'));
    assert.equal(await execute('return document.querySelector("#cell-1-1").value'), '11', 'revisar no sobrescribe la edición');
    assert.equal(await execute('return document.querySelector("#sheet-proposal").value'), pasted, 'la tabla sigue disponible durante la revisión');
    assert.equal(await execute('return document.querySelector("#cell-1-1").closest("td").querySelector("[data-change]") !== null'), true, 'el cambio aparece junto a B2');
    assert.equal(await execute('const button=document.querySelector("#cell-1-1").closest("td").querySelector(\'button[aria-label="Aceptar: B2"]\'); return button && document.getElementById(button.getAttribute("aria-describedby"))?.textContent.replace(/\\s+/g, " ").trim()'), 'Se quita: 11. Se pone: 12', 'la decisión describe los valores exactos de B2');
    await execute('localStorage.clear(); location.reload()');
    await until(() => execute('return document.querySelector("#cell-1-1")?.value === "10"'));

    await execute("const proposal=document.querySelector('#sheet-proposal'); proposal.value='No, lo tengo, gracias'; proposal.dispatchEvent(new Event('input',{bubbles:true})); [...document.querySelectorAll('button')].find((button)=>button.textContent.trim()==='Revisar propuesta').click()");
    assert.equal(await execute('return document.querySelector("#sheet-proposal").value'), 'No, lo tengo, gracias', 'la frase con coma se conserva para poder revisarla');
    assert.match(await execute('return document.body.textContent'), /No se pudo leer una tabla con 3 columnas/);
    assert.equal(await execute('return document.querySelectorAll("[data-change]").length'), 0, 'el texto ilegible no crea propuestas');
    await execute("const proposal=document.querySelector('#sheet-proposal'); proposal.value='```csv\\nProducto,Coste,Total\\nServicio,12,=B2*2\\n```'; proposal.dispatchEvent(new Event('input',{bubbles:true})); [...document.querySelectorAll('button')].find((button)=>button.textContent.trim()==='Revisar propuesta').click()");
    await until(() => execute('return document.querySelectorAll("[data-change]").length === 2'));
    assert.equal(await execute('return document.activeElement.dataset.change'), '1', 'tras pegar y revisar la tabla, el foco pasa al primer cambio, no a su botón');
    const names = await execute('return [...document.querySelectorAll("[data-change] button")].map(button=>button.getAttribute("aria-label"))');
    assert.deepEqual(names, ['Aceptar: A1', 'Rechazar: A1', 'Aceptar: B2', 'Rechazar: B2'], 'cada aceptar o rechazar anuncia su celda');
    const descriptions = await execute('return [...document.querySelectorAll("[data-change] button")].map(button=>document.getElementById(button.getAttribute("aria-describedby"))?.textContent.replace(/\\s+/g, " ").trim())');
    assert.deepEqual(descriptions, ['Se quita: Concepto. Se pone: Producto', 'Se quita: Concepto. Se pone: Producto', 'Se quita: 10. Se pone: 12', 'Se quita: 10. Se pone: 12'], 'y sus valores');
    // Con teclado: Tab lleva a «Aceptar» y a «Rechazar» en A1; al decidir, el foco pasa a B2.
    await key('\uE004');
    assert.equal(await execute('return document.activeElement.getAttribute("aria-label")'), 'Aceptar: A1');
    await key('\uE004');
    assert.equal(await execute('return document.activeElement.getAttribute("aria-label")'), 'Rechazar: A1');
    await key('\uE007');
    await until(() => execute('return document.querySelectorAll("[data-proposal-action]").length === 1 && document.activeElement.matches("[data-change]")'));
    assert.match(await execute('return document.activeElement.getAttribute("aria-label")'), /B2/, 'tras decidir, el foco pasa a la siguiente propuesta');
    await key('\uE004');
    await new Promise((resolve) => setTimeout(resolve, 600)); // Entre dos decisiones hace falta medio segundo.
    await key('\uE007');
    await until(() => execute('return document.querySelector("#cell-1-1")?.value === "12"'));
    assert.equal(await execute('return document.activeElement.id'), 'cell-1-1', 'tras la última decisión, el foco vuelve a su celda');
    assert.equal(await execute('return document.querySelector("#cell-0-0")?.value'), 'Concepto', 'rechazar conserva la celda original');
    assert.equal(await execute('return window.__spreadsheetDraftTest.calls.length'), 0, 'decidir cambios no envía mensajes');
    await execute("[...document.querySelectorAll('button')].find((button)=>button.textContent.trim()==='Restaurar revisión').click()");
    await until(() => execute('return document.querySelector("#cell-1-1")?.value === "10"'));
    assert.equal(await execute('return document.activeElement.id'), 'cell-1-1', 'al restaurar, el foco vuelve a la última celda trabajada');

    await execute("const cell=document.querySelector('#cell-1-2'); cell.value='=B2*3'; cell.dispatchEvent(new Event('input',{bubbles:true}))");
    await until(() => execute('return document.body.textContent.includes("Historial local")'));
    await execute("[...document.querySelectorAll('button')].find((button)=>button.textContent.trim()==='Restaurar revisión').click()");
    await until(() => execute('return document.querySelector("#cell-1-2")?.value === "=B2*2"'));
    assert.equal(await execute('return window.__spreadsheetDraftTest.calls.length'), 0, 'restaurar una revisión no envía nada');
    await execute("const cell=document.querySelector('#cell-1-2'); cell.value='=B2*3'; cell.dispatchEvent(new Event('input',{bubbles:true}))");
    await execute("document.querySelector('#sheet-range').value='C2'; document.querySelector('#sheet-range').dispatchEvent(new Event('input',{bubbles:true}))");
    const note = await find('#sheet-note');
    await command('POST', `/element/${note}/value`, { text: 'Verificar cálculo' });
    await key('\uE007'); // Enter ancla el comentario.
    await until(() => execute('return document.body.textContent.includes("C2: Verificar cálculo")'));
    assert.equal(await execute('return window.__spreadsheetDraftTest.calls.length'), 0, 'editar y comentar no envían nada');

    await command('POST', '/window/rect', { width: 480, height: 800 });
    await execute('window.dispatchEvent(new Event("resize"))');
    await until(() => execute('void document.documentElement.offsetWidth; return window.innerWidth <= 480 && document.documentElement.scrollWidth <= document.documentElement.clientWidth'));
    const viewport = await execute('const draft=document.querySelector(".sheet-draft").getBoundingClientRect(); return {innerWidth, draftLeft:draft.left, draftRight:draft.right, draftWidth:draft.width, gridWidth:document.querySelector(".grid-wrap").clientWidth, gridScrollWidth:document.querySelector(".grid-wrap").scrollWidth}');
    assert.ok(viewport.draftLeft >= 0 && viewport.draftRight <= viewport.innerWidth, `el editor queda dentro del viewport de 480 px: ${JSON.stringify(viewport)}`);
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true, 'la página no desborda horizontalmente a 480 px');
    assert.equal(await execute('return document.querySelector(".grid-wrap").scrollWidth >= document.querySelector(".grid-wrap").clientWidth'), true, 'la cuadrícula conserva desplazamiento horizontal utilizable');
    await execute('location.reload()');
    await until(() => execute('return document.querySelector("#cell-1-2")?.value === "=B2*3" && document.body.textContent.includes("C2: Verificar cálculo")'));

    // Intercepta el objeto descargado para inspeccionar el XML real del XLSX en Node.
    await execute(`window.__downloaded=[]; URL.createObjectURL=(blob)=>{window.__downloaded.push(blob);return 'blob:fake'}; URL.revokeObjectURL=()=>{};`);
    await execute("document.querySelector('button').focus()");
    assert.equal(await execute('return document.activeElement.textContent.trim()'), 'Cerrar revisión');
    await key('\uE004'); // Tab recorre controles accesibles con teclado.
    assert.notEqual(await execute('return document.activeElement.id'), '', 'el foco de teclado avanza a un control identificado');
    // La hoja tiene solo cálculos normales: la casilla llega marcada y el XLSX guarda las fórmulas.
    assert.equal(await execute('return document.querySelector(".formula-option input").checked'), true);
    await execute("document.querySelectorAll('.btn').item(2).click()");
    await until(() => execute('return window.__downloaded.length === 1'));
    assert.match(await execute('return document.body.textContent'), /Descargando «[^»]+\.xlsx». Suele quedar en tu carpeta de descargas\. La fórmula se ha guardado para que Excel haga las cuentas\./);
    const readDownload = () => command('POST', '/execute/async', { script: 'window.__downloaded[0].arrayBuffer().then(buffer=>arguments[arguments.length-1](Array.from(new Uint8Array(buffer))))', args: [] });
    const optedInBytes = await readDownload();
    const optedInXml = readStoredZip(Uint8Array.from(optedInBytes)).get('xl/worksheets/sheet1.xml')!;
    assert.match(optedInXml, /<f>B2\*3<\/f>/, 'el opt-in explícito genera la fórmula en XLSX');

    // Desmarcarla a mano manda sobre el valor por defecto.
    await execute('window.__downloaded=[]; document.querySelector(".formula-option input").click()');
    await execute("document.querySelectorAll('.btn').item(2).click()");
    await until(() => execute('return window.__downloaded.length === 1'));
    const defaultBytes = await readDownload();
    const defaultXml = readStoredZip(Uint8Array.from(defaultBytes)).get('xl/worksheets/sheet1.xml')!;
    assert.match(defaultXml, /<c r="C2" t="inlineStr"><is><t xml:space="preserve">=B2\*3<\/t>/, 'desmarcada a mano, el prefijo igual sigue siendo texto inerte');
    assert.match(await execute('return document.body.textContent'), /La celda con «=» se ha guardado como texto\./);

    await execute('const cell=document.querySelector("#cell-1-2"); cell.value=\'=HYPERLINK("x","y")\'; cell.dispatchEvent(new Event("input",{bubbles:true}))');
    await until(() => execute('return document.body.textContent.includes("HYPERLINK, que puede pedir o abrir algo de fuera")'));
    assert.equal(await execute('return document.querySelector(".formula-option input").checked'), false);
    await execute('document.querySelector(".formula-option input").click()');
    assert.equal(await execute('return document.querySelector(".formula-option input").checked'), true, 'la elección manual prevalece ante HYPERLINK');
    await execute('const cell=document.querySelector("#cell-1-2"); cell.value="=B2*3"; cell.dispatchEvent(new Event("input",{bubbles:true}))');

    await until(() => execute('return !document.querySelector("button.primary")?.disabled'));
    await execute('document.querySelector("button.primary").scrollIntoView({ block: "center" })');
    const send = await find('button.primary');
    await command('POST', `/element/${send}/click`, {});
    await until(() => execute('return window.__spreadsheetDraftTest.calls.length === 1'));
    assert.equal(await execute('return window.__spreadsheetDraftTest.calls.length'), 1, 'se envía exactamente un mensaje');
    const sent = await execute('return window.__spreadsheetDraftTest.calls[0]');
    assert.equal(sent.channel, 'canal-hoja-fake', 'se usa el canal donde se abrió la hoja');
    assert.match(sent.text, /Servicio,10,=B2\*3/);
    assert.match(sent.text, /C2: Verificar cálculo/);
    assert.equal(await execute('return document.querySelector("button.primary").disabled'), true, 'el envío queda bloqueado tras aceptar');
    const finalViewport = await execute('const draft=document.querySelector(".sheet-draft").getBoundingClientRect(); return {innerWidth, draftLeft:draft.left, draftRight:draft.right, gridWidth:document.querySelector(".grid-wrap").clientWidth, gridScrollWidth:document.querySelector(".grid-wrap").scrollWidth}');
    assert.ok(finalViewport.draftLeft >= 0 && finalViewport.draftRight <= finalViewport.innerWidth, `el editor sigue dentro del viewport tras enviar: ${JSON.stringify(finalViewport)}`);
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true, 'el estado enviado tampoco desborda la página');
  } finally {
    if (session && driver?.exitCode === null) {
      try { const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7); if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' }); } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

function readStoredZip(bytes: Uint8Array): Map<string, string> {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength); const decoder = new TextDecoder(); const entries = new Map<string, string>(); let offset = 0;
  while (offset + 30 <= bytes.length && view.getUint32(offset, true) === 0x04034b50) {
    const nameLength = view.getUint16(offset + 26, true); const extraLength = view.getUint16(offset + 28, true); const size = view.getUint32(offset + 18, true); const nameAt = offset + 30;
    const name = decoder.decode(bytes.subarray(nameAt, nameAt + nameLength)); const dataAt = nameAt + nameLength + extraLength;
    entries.set(name, decoder.decode(bytes.subarray(dataAt, dataAt + size))); offset = dataAt + size;
  }
  return entries;
}
async function freePort(): Promise<number> {
  const server = createNetServer(); await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const address = server.address() as { port: number }; await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve())); return address.port;
}
async function until<T>(probe: () => Promise<T | false | null>, process?: ReturnType<typeof spawn>): Promise<T> {
  const deadline = Date.now() + 15_000; let lastError: unknown;
  while (Date.now() < deadline) {
    if (process?.exitCode !== null && process?.exitCode !== undefined) throw new Error(`ChromeDriver terminó (${process.exitCode})`);
    try { const value = await probe(); if (value !== false && value !== null) return value as T; } catch (error) { lastError = error; }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`Se agotó la espera${lastError ? `: ${lastError}` : ''}`);
}
