// «Tomar el control» con el chat y «Te necesita» reales: una sola tarjeta que cambia de fase, con
// ratón de verdad y datos ficticios.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import { after, before, test } from 'node:test';
import { createServer } from './vite-server.ts';

const ready = ['chromedriver', 'chromium'].every((name) => spawnSync(name, ['--version'], { stdio: 'ignore' }).status === 0);
let vite: Awaited<ReturnType<typeof createServer>>;
let driver: ReturnType<typeof spawn> | undefined;
let session = '';
let driverPort = 0;
let page = '';

async function wd(method: string, route: string, body?: unknown): Promise<any> {
  const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
  const result = await response.json() as { value?: any };
  if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
  return result.value;
}
const run = (script: string) => wd('POST', `/session/${session}/execute/sync`, { script, args: [] });
const cdp = (cmd: string, params: unknown) => wd('POST', `/session/${session}/goog/cdp/execute`, { cmd, params });
const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(probe: () => Promise<unknown>, what = 'la condición') {
  const deadline = Date.now() + 12_000;
  while (Date.now() < deadline) {
    if (await probe()) return;
    await wait(25);
  }
  throw new Error(`Se agotó la espera de ${what}`);
}
async function open(view = 'chat', skin = 'noche') {
  await wd('POST', `/session/${session}/url`, { url: `${page}?view=${view}&skin=${skin}` });
  await until(() => run('return !!window.__handoff'), view);
  await wait(300);
}
const event = (call: string) => run(`return window.__handoff.${call}`);
const calls = (): Promise<string[]> => run('return [...window.__handoff.calls]');
const card = (): Promise<string> => run('return document.querySelector("section.question")?.innerText.replace(/\\s+/g, " ") ?? ""');
const settled = (): Promise<string[]> => run('return [...document.querySelectorAll(".settled summary")].map((x) => x.textContent.replace(/\\s+/g, " ").trim())');
async function press(label: string) {
  const find = `[...document.querySelectorAll('section.question button, .actions button')].find((b) => b.textContent.trim().replace(/^\\d /, '') === ${JSON.stringify(label)})`;
  await until(() => run(`return !!${find}`), `«${label}»`);
  // La tarjeta llega o cambia de fase: se espera lo que pide la protección contra pulsaciones seguidas.
  await wait(650);
  const at = await run(`const b = ${find}; b.scrollIntoView({ block: 'nearest' }); const r = b.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }`);
  for (const type of ['mousePressed', 'mouseReleased']) await cdp('Input.dispatchMouseEvent', { type, ...at, button: 'left', clickCount: 1 });
}
async function capture(name: string) {
  const folder = process.env.OMABOT_HANDOFF_CAPTURES;
  if (!folder) return;
  await wait(500);
  await mkdir(folder, { recursive: true });
  await writeFile(`${folder}/${name}.png`, Buffer.from(await wd('GET', `/session/${session}/screenshot`), 'base64'));
}

before(async () => {
  if (!ready) return;
  vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, logLevel: 'error', optimizeDeps: { noDiscovery: true, include: [] } });
  await vite.listen();
  page = `http://127.0.0.1:${(vite.httpServer?.address() as { port: number }).port}/tests/fixtures/browser-handoff.html`;
  const server = createNetServer();
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  driverPort = (server.address() as { port: number }).port;
  await new Promise((resolve) => server.close(resolve));
  driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
  await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } }, 'chromedriver');
  session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
    args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1000,760'] } } } })).sessionId;
});
after(async () => {
  if (session) await wd('DELETE', `/session/${session}`).catch(() => {});
  driver?.kill('SIGTERM');
  await vite?.close();
});
const browserTest = (name: string, body: () => Promise<void>) => test(name, { skip: !ready && 'Chromium y ChromeDriver no están instalados', timeout: 90_000 }, body);


browserTest('una sola tarjeta acompaña desde que lo pide hasta que se le devuelve', async () => {
  await open();
  await event('card("asking")');
  await until(async () => (await card()).includes('te necesita un momento'));
  assert.equal(await run('return document.querySelector("section.question .site").textContent'), 'luzclara.example');
  assert.match(await card(), /quedan 10 minutos/);
  await capture('1-pide');
  await run('document.querySelector("section.question").dataset.same = "sí"');
  await press('Tomar el control');
  await until(async () => (await card()).includes('Abriendo la ventana'));
  assert.equal(await run('return document.querySelectorAll("section.question .option").length'), 0, 'nada que pulsar mientras se abre');
  await capture('2-abriendo');
  await event('card("control")');
  await until(async () => (await card()).includes('Atlas no ve ni toca nada'));
  await capture('3-control');
  await press('Necesito más tiempo');
  await event('card("control", 1.5)');
  await until(async () => (await card()).includes('queda'));
  await capture('4-poco-tiempo');
  await press('Listo, sigue tú');
  await until(async () => !(await card()));
  await event('state("working")');
  await until(async () => (await settled()).length === 1);
  assert.deepEqual(await settled(), ['Le has devuelto el navegador luzclara.example'], 'solo se cuenta el final');
  assert.match(await run('return document.querySelector(".settled [role=img], .settled svg[aria-label]")?.getAttribute("aria-label") ?? ""'), /celebrando/);
  await capture('5-devuelto');
  assert.deepEqual(await calls(), ['Tomar el control', 'Necesito más tiempo', 'Listo, sigue tú']);
});

browserTest('si caduca o se cierra, se vuelve a abrir desde la misma tarjeta y conserva el foco', async () => {
  await open();
  await event('card("control")');
  await until(async () => (await card()).includes('está en pausa'));
  await run('document.querySelector("section.question").dataset.same = "sí"; document.querySelector("section.question .option").focus()');
  await event('expire()');
  await until(async () => (await card()).includes('Ha terminado el control. Un momento'));
  await event('card("closed")');
  await until(async () => (await card()).includes('Se ha cerrado la ventana'));
  assert.equal(await run('return document.querySelector("section.question").dataset.same'), 'sí', 'es la misma tarjeta');
  assert.equal(await run('return document.querySelectorAll("section.question").length'), 1);
  assert.equal(await run('return !!document.activeElement.closest("section.question")'), true, 'el foco sigue en la tarjeta');
  await capture('6-cerrada');
  await press('Abrir otra vez');
  await event('card("failed")');
  await until(async () => (await card()).includes('No he podido abrir'));
  await capture('7-no-se-abre');
  await press('No he podido');
  await until(async () => (await settled())[0] === 'No has podido y ya lo sabe luzclara.example');
});

browserTest('volver tarde no obliga a empezar de cero', async () => {
  await open();
  await event('card("asking")');
  await until(async () => (await card()).includes('te necesita'));
  await event('expire()');
  await event('state("idle")');
  await until(async () => (await card()).includes('Se quedó sin entrar'));
  await capture('8-tarde');
  await press('Ya puedo, pídemelo otra vez');
  await until(async () => !(await card()));
  assert.deepEqual(await calls(), ['mensaje:dm:Ya puedo. Vuelve a pasarme el navegador para luzclara.example y sigue por donde ibas.']);
});

browserTest('agotado todo el tiempo, queda a mano volver a pedirlo', async () => {
  await open();
  await event('card("control", 0)');
  await until(async () => (await card()).includes('está en pausa'));
  assert.equal(await run('return document.querySelector("section.question .time").closest("[aria-live]")'), null);
  await wait(600);
  await event('expire()');
  await until(async () => (await card()).includes('Se acabó el tiempo de control.'));
  assert.doesNotMatch(await card(), /Cerrando la ventana|Se ha cerrado la ventana/);
  assert.equal(await run('return document.querySelectorAll("section.question").length'), 1);
  assert.equal(await run('return document.querySelectorAll("section.question .option, section.question .time").length'), 0);
  assert.deepEqual(await calls(), []);
  assert.match(await card(), /sigue esperando/);
  await event('state("working")');
  await until(async () => (await card()).includes('Ya puedo, pídemelo otra vez'));
});

browserTest('parar el turno con la ventana abierta no deja la tarjeta a medias', async () => {
  for (const order of [['expire()', 'state("idle")'], ['state("idle")', 'expire()']]) {
    await open();
    await event('card("control")');
    await until(async () => (await card()).includes('está en pausa'));
    for (const step of order) await event(step);
    await until(async () => !(await card()), order.join(' y '));
  }
});

browserTest('«Te necesita» dice lo mismo, sin campo para escribir', async () => {
  await open('inbox');
  await event('card("asking")');
  await until(() => run('return !!document.querySelector(".detail .site")'));
  assert.equal(await run('return document.querySelectorAll(".detail input").length'), 0);
  assert.match(await run('return document.querySelector(".item").innerText'), /Te pasa el navegador/);
  assert.equal(await run('return document.querySelector(".item .title").textContent.trim()'), 'Atlas te necesita en luzclara.example');
  await capture('9-te-necesita');
  await press('Tomar el control');
  await until(async () => (await calls()).includes('Tomar el control'));
});

browserTest('se lee en todas las pieles y en estrecho', async () => {
  for (const skin of ['grafito', 'calido', 'claro']) {
    await open('chat', skin);
    await event('card("control")');
    await until(async () => (await card()).includes('no ve ni toca nada'));
    await capture(`piel-${skin}`);
  }
  await cdp('Emulation.setDeviceMetricsOverride', { width: 480, height: 760, deviceScaleFactor: 1, mobile: false });
  await open();
  await event('card("control")');
  await until(async () => (await card()).includes('no ve ni toca nada'));
  assert.ok(await run('const c = document.querySelector("section.question"); return c.scrollWidth <= c.clientWidth && c.getBoundingClientRect().right <= innerWidth'));
  await capture('estrecho');
  await cdp('Emulation.clearDeviceMetricsOverride', {});
});
