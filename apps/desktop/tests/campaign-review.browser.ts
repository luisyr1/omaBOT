// Revisión de campaña multicanal con el componente real, portapapeles y puente fake, sin red ni datos reales.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtemp, readdir, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';

test('CampaignReview: muestra ficha y versión, edita, recalcula avisos por pieza y copia sin enviar nada', { timeout: 120_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const downloads = await mkdtemp(join(tmpdir(), 'campaign-'));
  t.after(() => rm(downloads, { recursive: true, force: true }));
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
    const created = await wd('POST', '/session', { capabilities: { alwaysMatch: {
      browserName: 'chrome', 'goog:loggingPrefs': { performance: 'ALL' },
      'goog:chromeOptions': {
        args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1280,800'],
        prefs: { 'download.default_directory': downloads, 'download.prompt_for_download': false },
      },
    } } });
    session = created.sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const execute = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const find = async (selector: string) => (await command('POST', '/element', { using: 'css selector', value: selector }))[ELEMENT] as string;
    const value = async (selector: string, text: string) => {
      const element = await find(selector);
      await command('POST', `/element/${element}/clear`, {});
      await command('POST', `/element/${element}/value`, { text });
    };
    const flagsOf = (index: number) => execute(`return document.querySelector(".campaign article:nth-of-type(${index}) .flags").textContent`);
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/campaign-review.html` });
    await until(() => execute('return !!document.querySelector("#campaign-heading")'));
    await execute('localStorage.clear(); location.reload()');
    await until(() => execute('return !!document.querySelector("#campaign-heading")'));

    assert.match(await execute('return document.querySelector("#campaign-profile-heading").textContent'), /Norte Legal \(ficticia\) · versión 3/);
    assert.equal(await execute('return document.querySelectorAll(".campaign article").length'), 3, 'hay tres piezas');
    for (const index of [1, 2, 3]) assert.match(await flagsOf(index), /Cifra sin fuente/, 'cada pieza lleva sus avisos al lado');

    await value('.campaign article:nth-of-type(2) textarea', 'Demo gratis para su despacho');
    await until(async () => /Término prohibido.*gratis/.test(await flagsOf(2)));
    assert.doesNotMatch(await flagsOf(1), /Término prohibido/, 'el aviso solo aparece en la pieza editada');
    assert.doesNotMatch(await flagsOf(3), /Término prohibido/);

    await execute('const s=document.querySelector(".campaign article:nth-of-type(2) select"); s.value="marca-norte-video"; s.dispatchEvent(new Event("change",{bubbles:true}))');
    await until(async () => /miniatura.*enlace/.test(await flagsOf(2)));
    assert.doesNotMatch(await flagsOf(1), /miniatura/);
    await execute('const s=document.querySelector(".campaign article:nth-of-type(3) select"); s.value="marca-norte-image"; s.dispatchEvent(new Event("change",{bubbles:true}))');
    await until(async () => /texto alternativo/.test(await flagsOf(3)));

    await value('.campaign article:nth-of-type(3) input', 'Título revisado');
    await execute('document.querySelector(".campaign article:nth-of-type(3) .fields button").click()');
    await until(() => execute('return window.__campaignReviewTest.copied.length === 1'));
    const copied = await execute('return window.__campaignReviewTest.copied[0]');
    assert.ok(copied.startsWith('Título revisado\n\n'), 'se copia el texto editado');
    assert.ok(!copied.includes('Cifra sin fuente'), 'los avisos no se copian');
    assert.match(await execute('return document.querySelector(".campaign [role=status]").textContent'), /No se ha enviado ni publicado nada/);

    await execute('location.reload()');
    await until(() => execute('return !!document.querySelector("#campaign-heading")'));
    assert.equal(await execute('return document.querySelector(".campaign article:nth-of-type(2) textarea").value'), 'Demo gratis para su despacho', 'las ediciones se conservan en local');

    assert.match(await execute('return document.querySelector(".campaign .profile").textContent'), /Ejemplos aprobados.*Le informamos de las novedades del trimestre/s);

    await value('.brief input:not([type=date])', 'Lanzamiento de otoño');
    await execute('document.querySelector(".brief button[type=submit]").click()');
    await until(() => execute('return !!document.querySelector(".campaign article:nth-of-type(2) .proposal")'));
    assert.equal(await execute('return document.querySelector(".campaign article:nth-of-type(2) textarea").value'), 'Demo gratis para su despacho', 'cambiar el encargo conserva las ediciones');
    assert.match(await execute('return document.querySelector(".campaign article:nth-of-type(2) .proposal pre").textContent'), /Lanzamiento de otoño/);
    assert.equal(await execute('return document.querySelector(".campaign article:nth-of-type(1) .proposal")'), null, 'la pieza sin editar toma el texto nuevo sin propuesta');

    // Cambio de oferta desde la pantalla: solo la pieza que menciona el precio recibe propuesta.
    // La pieza 3 también tiene ediciones (el título), así que el encargo nuevo le deja propuesta: se descartan ambas.
    for (const index of [2, 3]) {
      await execute(`document.querySelectorAll(".campaign article:nth-of-type(${index}) .proposal button")[1].click()`);
      await until(() => execute(`return !document.querySelector(".campaign article:nth-of-type(${index}) .proposal")`));
    }
    await value('.campaign article:nth-of-type(2) textarea', 'Demo por 10 € hasta el 15 de abril');
    await value('.offer input[name=offer-before-price]', '10 €');
    await value('.offer input[name=offer-after-price]', '12 €');
    await execute('document.querySelector(".offer button[type=submit]").click()');
    await until(() => execute('return !!document.querySelector(".campaign article:nth-of-type(2) .proposal")'));
    const summary = await execute('return document.querySelector(".offer-summary").textContent');
    assert.match(summary, /Correo: Cambia.*«10 €» → «12 €»/s);
    assert.match(summary, /Página: No cambia/);
    assert.match(summary, /Publicación: No cambia/);
    assert.equal(await execute('return document.querySelector(".campaign article:nth-of-type(2) textarea").value'), 'Demo por 10 € hasta el 15 de abril', 'proponer no cambia el texto');
    assert.match(await execute('return document.querySelector(".campaign article:nth-of-type(2) .proposal").textContent'), /Cambio de oferta: Precio.*Demo por 12 € hasta el 15 de abril/s);
    assert.equal(await execute('return document.querySelectorAll(".campaign .proposal").length'), 1, 'las piezas que no lo mencionan no reciben propuesta');
    // Si la persona sigue escribiendo, la propuesta se retira con un aviso en vez de borrar lo nuevo al aceptarla.
    await value('.campaign article:nth-of-type(2) textarea', 'Demo por 10 € hasta el 15 de abril');
    await until(() => execute('return !document.querySelector(".campaign article:nth-of-type(2) .proposal")'));
    assert.match(await execute('return document.querySelector(".offer-summary").textContent'), /Correo: Propuesta retirada/);
    assert.match(await execute('return document.querySelector(".campaign [role=status]").textContent'), /Vuelve a pulsar «Proponer cambios de oferta»/);
    await execute('document.querySelector(".offer button[type=submit]").click()');
    await until(() => execute('return !!document.querySelector(".campaign article:nth-of-type(2) .proposal")'));
    await execute('document.querySelector(".campaign article:nth-of-type(2) .proposal button").click()');
    await until(async () => (await execute('return document.querySelector(".campaign article:nth-of-type(2) textarea").value')) === 'Demo por 12 € hasta el 15 de abril');
    const link = await find('.campaign article:nth-of-type(2) a[download]');
    await command('POST', `/element/${link}/click`, {});
    const exported = await until(async () => {
      const file = (await readdir(downloads)).find(name => name.endsWith('-email.json'));
      return file ? JSON.parse(await readFile(join(downloads, file), 'utf8')) : null;
    });
    assert.equal(exported.brand.id, 'marca-norte');
    assert.equal(exported.piece.channel, 'email');
    assert.match(exported.requirements[0], /miniatura.*enlace/);
    assert.equal(exported.asset.id, 'marca-norte-video');
    assert.equal(exported.offerVersion, 2);
    assert.equal(exported.piece.body, 'Demo por 12 € hasta el 15 de abril');

    await execute('const s=document.querySelector(".brief select"); s.value="marca-sur"; s.dispatchEvent(new Event("change",{bubbles:true}))');
    await execute('document.querySelector(".brief button[type=submit]").click()');
    await until(() => execute('return !!document.querySelector(".campaign .confirm")'));
    assert.match(await execute('return document.querySelector("#campaign-profile-heading").textContent'), /Norte Legal/, 'sin confirmar no se cambia de ficha');
    await execute('document.querySelector(".campaign .confirm button").click()');
    await until(async () => /Sur Snacks \(ficticia\) · versión 1/.test(await execute('return document.querySelector("#campaign-profile-heading").textContent')));
    assert.match(await flagsOf(1), /Sin avisos/, 'la otra ficha no tiene cifras sin fuente');
    assert.equal(await execute('return document.querySelector(".campaign article:nth-of-type(2) select").value'), '');
    assert.equal(await execute('return document.querySelector(".offer input[name=offer-before-price]").value'), '');
    assert.equal(await execute('return document.querySelector("article option[value^=marca-norte]")'), null);

    const requestSwitch = async (id: string) => {
      await execute(`const s=document.querySelector(".brief select"); s.value="${id}"; s.dispatchEvent(new Event("change",{bubbles:true}))`);
      await execute('document.querySelector(".brief button[type=submit]").click()');
      return until(() => execute('return document.querySelector(".confirm")?.textContent ?? null'));
    };
    const cancel = () => execute('document.querySelector(".confirm button:last-child").click()');
    const confirm = () => execute('document.querySelector(".confirm button").click()');
    await value('.offer input[name=offer-before-offer]', 'Lanzamiento de otoño');
    assert.match(await requestSwitch('marca-norte'), /formulario de oferta/);
    await cancel();
    await value('.offer input[name=offer-after-offer]', 'Lanzamiento de invierno');
    await execute('document.querySelector(".offer button[type=submit]").click()');
    assert.match(await requestSwitch('marca-norte'), /Propuestas pendientes/);
    await cancel();
    await execute('location.reload()');
    await until(() => execute('return !!document.querySelector(".proposal")'));
    assert.match(await requestSwitch('marca-norte'), /Propuestas pendientes/);
    await cancel();
    await execute('const s=document.querySelector(".brief select"); s.value="marca-sur"; s.dispatchEvent(new Event("change",{bubbles:true}))');
    await execute('document.querySelector(".brief button[type=submit]").click()');
    assert.equal(await execute('return document.querySelector(".confirm")'), null);
    await execute('location.reload()');
    await until(() => execute('return document.querySelector(".proposal pre")?.textContent.includes("Lanzamiento de invierno")'));
    await value('.brief input:not([type=date])', 'Nuevo lanzamiento');
    await execute('document.querySelector(".brief button[type=submit]").click()');
    assert.match(await execute('return document.querySelector(".confirm").textContent'), /descarta las propuestas de oferta/);
    await cancel();
    assert.match(await execute('return document.querySelector(".proposal pre").textContent'), /Lanzamiento de invierno/);
    assert.match(await requestSwitch('marca-norte'), /Propuestas pendientes/);
    await confirm();
    await until(() => execute('return !document.querySelector(".proposal")'));
    assert.equal(await execute('return document.querySelector(".offer input[name=offer-after-offer]").value'), '');

    await execute('const s=document.querySelector("article:nth-of-type(2) select"); s.value="marca-norte-video"; s.dispatchEvent(new Event("change",{bubbles:true}))');
    assert.match(await requestSwitch('marca-sur'), /en correo\./);
    for (const text of ['Nueva edición', 'Otra edición en la misma pieza']) {
      await value('article:nth-of-type(3) textarea', text);
      assert.equal(await execute('return document.querySelector(".confirm")'), null);
      assert.match(await requestSwitch('marca-sur'), /correo, publicación/);
    }
    await execute('const s=document.querySelector(".brief select"); s.value="marca-norte"; s.dispatchEvent(new Event("change",{bubbles:true}))');
    assert.equal(await execute('return document.querySelector(".confirm")'), null);
    await execute('location.reload()');
    await until(() => execute('return document.querySelector("article:nth-of-type(3) textarea")?.value === "Otra edición en la misma pieza"'));
    assert.equal(await execute('return window.__campaignReviewTest.sent.length'), 0, 'editar, copiar y regenerar no envían nada al chat');

    const logs = await command('POST', '/se/log', { type: 'performance' });
    const requests: string[] = [];
    for (const entry of logs) {
      const { method, params } = JSON.parse(entry.message).message;
      if (method === 'Network.requestWillBeSent') requests.push(params.request.url);
      if (method === 'Network.webSocketCreated') requests.push(params.url);
    }
    assert.ok(requests.some(url => url.startsWith(`http://127.0.0.1:${appPort}/`)), 'se registró la navegación local');
    for (const url of requests) {
      if (/^(https?|wss?):/.test(url)) assert.equal(new URL(url).host, `127.0.0.1:${appPort}`, 'sin solicitudes externas');
    }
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
