// Una pulsación, una decisión, y lo que se enseña es lo que omabotd aceptó. Con el chat, «Te
// necesita», el panel y el editor de agentes reales, ratón y teclado de verdad y datos ficticios.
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
async function open(view: string) {
  await wd('POST', `/session/${session}/url`, { url: `${page}?view=${view}` });
  await until(() => run('return !!window.__decisions'), view);
  await run('localStorage.clear()');
}
const calls = (): Promise<string[]> => run('return [...window.__decisions.calls]');
type Spot = { x: number; y: number };
/** Centro del botón visible que empieza por `label`; con varios, el último. */
const spot = (label: string): Promise<Spot | null> => run(`const found = [...document.querySelectorAll('button')].filter((b) =>
  !b.closest('[data-leaving], .farewell') && b.offsetWidth && b.textContent.trim().replace(/^\\d /, '').startsWith(${JSON.stringify(label)})).at(-1);
  if (!found) return null; const r = found.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 };`);
/** Lo mismo, cuando ya no se mueve: una tarjeta que está llegando tiene el botón en otro sitio. */
async function settledSpot(label: string): Promise<Spot> {
  let last: Spot | null = null;
  await until(async () => {
    const [at, moving] = [await spot(label), await run('return document.getAnimations().some((a) => a.playState === "running" && a.effect.getComputedTiming().iterations !== Infinity)')];
    const still = !moving && !!at && !!last && Math.hypot(at.x - last.x, at.y - last.y) < 0.5;
    last = at;
    return still;
  }, `«${label}» quieto`);
  return last!;
}
/** Ahora, en segundos: la hora de una pulsación para CDP. */
const now = () => Date.now() / 1000;
/**
 * `timestamp` es cuándo se pulsó; sin él, cuando llega. Dos pulsaciones «seguidas» llevan siempre su hora: con la
 * máquina cargada pueden atenderse separadas. Entre ellas se espera `LATE` a propósito, que es más que la protección.
 */
async function click(at: Spot, clickCount = 1, timestamp?: number) {
  for (const type of ['mousePressed', 'mouseReleased']) await cdp('Input.dispatchMouseEvent', { type, ...at, button: 'left', clickCount, timestamp });
}
const LATE = 600;
const enter = (autoRepeat = false, timestamp?: number) => cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r', autoRepeat, timestamp });
const release = (timestamp?: number) => cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, timestamp });
async function capture(name: string) {
  const folder = process.env.OMABOT_DECISION_CAPTURES;
  if (!folder) return;
  await mkdir(folder, { recursive: true });
  await writeFile(`${folder}/${name}.png`, Buffer.from(await wd('GET', `/session/${session}/screenshot`), 'base64'));
}
const settledLine = () => run(`const line = document.querySelector('.settled'); return line && { tone: ['yes', 'no', 'done'].find((tone) => line.classList.contains(tone)), text: line.querySelector('summary').textContent.replace(/\\s+/g, ' ').trim() }`);

before(async () => {
  if (!ready) return;
  vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, logLevel: 'error', optimizeDeps: { noDiscovery: true, include: [] } });
  await vite.listen();
  page = `http://127.0.0.1:${(vite.httpServer?.address() as { port: number }).port}/tests/fixtures/decisions.html`;
  const server = createNetServer();
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  driverPort = (server.address() as { port: number }).port;
  await new Promise((resolve) => server.close(resolve));
  driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
  await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } }, 'chromedriver');
  session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
    args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1000,900'] } } } })).sessionId;
});
after(async () => {
  if (session) await wd('DELETE', `/session/${session}`).catch(() => {});
  driver?.kill('SIGTERM');
  await vite?.close();
});
const browserTest = (name: string, body: () => Promise<void>) => test(name, { skip: !ready && 'Chromium y ChromeDriver no están instalados', timeout: 90_000 }, body);

browserTest('el origen de un borrador cambia con el idioma de la bandeja', async () => {
  await open('bandeja');
  await run("window.__decisions.inbox('draft'); window.__decisions.language('es')");
  await until(() => run("return document.body.textContent.includes('Servicio de proyectos')"), 'origen en español');
  await run("window.__decisions.language('en')");
  await until(() => run("return document.body.textContent.includes('Project service')"), 'origen en inglés');
});

browserTest('el chat solo cuenta como respondido lo que omabotd ha aceptado', async () => {
  await open('chat');
  // Otro cliente la resolvió antes: no se dice que se respondió «Permitir».
  await run('window.__decisions.permissions("low"); window.__decisions.resolvedElsewhere()');
  await until(() => spot('Permitir'));
  await run('document.querySelector("button.option").click()');
  await until(() => run('return !document.querySelector("section.question")'));
  await wait(150);
  assert.deepEqual(await settledLine(), { tone: 'done', text: 'Resuelta Abre p1' });
  // Lo mismo con una reacción.
  await open('chat');
  await run('window.__decisions.yesNo(); window.__decisions.resolvedElsewhere()');
  await until(() => run('return !!document.querySelector("button.react")'));
  await run('document.querySelector("button.react").click()');
  await until(() => run('return !document.querySelector("section.question")'));
  await wait(150);
  assert.equal((await settledLine()).text, 'Resuelta ¿Seguimos con q1?');
  // Aceptada, sí se dice.
  await open('chat');
  await run('window.__decisions.permissions("low")');
  await until(() => spot('Permitir'));
  await run('document.querySelector("button.option").click()');
  await until(async () => (await settledLine())?.text === 'Respondiste «Permitir» Abre p1', 'la línea con lo respondido');
  assert.equal((await settledLine()).tone, 'yes');
});

browserTest('solo se destaca «Permitir» con riesgo bajo', async () => {
  await open('chat');
  for (const [risk, main] of [['low', 1], ['medium', 0], ['high', 0], ['otro', 0]] as const) {
    await run(`window.__decisions.permissions(${JSON.stringify(risk)})`);
    await until(() => run(`return !!document.querySelector('.explain.${risk}')`));
    assert.equal(await run('return document.querySelectorAll(".option.main").length'), main, risk);
  }
});

browserTest('en el chat, un doble clic o Intro repetido deciden una sola petición', async () => {
  for (const clickCount of [2, 1]) {
    await open('chat');
    await run('window.__decisions.permissions("low", "low")');
    await until(() => run('return document.querySelectorAll("section.question").length === 2'));
    await wait(700);
    const at = (await spot('Permitir'))!;
    const pressed = now();
    await click(at, 1, pressed);
    await until(() => run('return document.querySelectorAll("section.question").length === 1'));
    await wait(LATE);
    await click(at, clickCount, pressed + 0.2);
    await wait(100);
    assert.deepEqual(await calls(), ['Permitir:p2'], `segundo clic con contador ${clickCount}`);
    // Pasada la espera, la que ha bajado se decide en el mismo sitio.
    await wait(700);
    const next = (await spot('Permitir'))!;
    assert.ok(Math.hypot(next.x - at.x, next.y - at.y) < 8, 'la otra tarjeta ocupa ese sitio');
    await click(at);
    await until(async () => (await calls()).length === 2);
    assert.deepEqual(await calls(), ['Permitir:p2', 'Permitir:p1']);
  }
  // Con el teclado: ni mantener Intro ni pulsarlo dos veces decide otra ni manda el borrador.
  await open('chat');
  await run('window.__decisions.permissions("low", "low")');
  await until(() => run('return document.querySelectorAll("section.question").length === 2'));
  await run(`const input = document.querySelector('#msg'); input.value = 'a medias'; input.dispatchEvent(new Event('input', { bubbles: true }));
    document.querySelector('button.option').focus()`);
  const held = now();
  await enter(false, held);
  await enter(true, held + 0.05);
  await until(() => run('return document.activeElement.id === "msg"'));
  await wait(LATE);
  await enter(true, held + 0.1);
  await release(held + 0.15);
  await enter(false, held + 0.3);
  await release(held + 0.35);
  await wait(150);
  assert.deepEqual(await calls(), ['Permitir:p1']);
  assert.equal(await run('return document.querySelector("#msg").value'), 'a medias');
  // Con la app atascada, el segundo Intro se atiende tarde, pero se pulsó enseguida.
  await open('chat');
  await run('window.__decisions.permissions("low", "low")');
  await until(() => run('return document.querySelectorAll("section.question").length === 2'));
  await run(`const input = document.querySelector('#msg'); input.value = 'a medias'; input.dispatchEvent(new Event('input', { bubbles: true }));
    document.querySelector('button.option').focus()`);
  const pressed = now();
  await enter(false, pressed);
  await release(pressed + 0.05);
  await wait(800);
  await enter(false, pressed + 0.2);
  await release(pressed + 0.25);
  await wait(150);
  assert.deepEqual(await calls(), ['Permitir:p1'], 'con la app atascada');
  assert.equal(await run('return document.querySelector("#msg").value'), 'a medias', 'no manda el borrador');
});

browserTest('en el panel, un doble clic decide una sola tarjeta, sea lo que sea', async () => {
  await open('inbox');
  for (const [kind, label, call] of [['proposal', 'Aceptar', 'acceptProfileProposal'], ['question', 'Sí', 'Sí'], ['draft', 'Enviar', 'sendDraft']] as const) {
    await run(`window.__decisions.inbox(${JSON.stringify(kind)})`);
    await until(() => spot(label), label);
    await wait(700);
    const at = (await spot(label))!;
    const pressed = now();
    await click(at, 1, pressed);
    await until(() => run('return document.querySelectorAll(".list > .item:not([data-leaving])").length === 1'), `${kind}: la siguiente`);
    await until(async () => { const next = await spot(label); return next && Math.hypot(next.x - at.x, next.y - at.y) < 14; }, `${kind}: mismo sitio`);
    await wait(LATE);
    await click(at, 1, pressed + 0.2);
    await wait(100);
    assert.deepEqual(await calls(), [`${call}:${kind}-1`], kind);
    await wait(600);
    await click(at);
    await until(async () => (await calls()).length === 2, `${kind}: la segunda, pasada la espera`);
  }
});

const note = () => run(`return document.querySelector('.decision-note[role=status]').textContent`);

browserTest('con el doble clic lento del sistema se decide a ritmo tranquilo, y lo ignorado se dice', async () => {
  await open('chat');
  await run('window.__decisions.permissions("low", "low", "low")');
  await until(() => run('return document.querySelectorAll("section.question").length === 3'));
  await wait(700);
  const at = (await spot('Permitir'))!;
  const pressed = now();
  await click(at, 1, pressed);
  await until(() => run('return document.querySelectorAll("section.question").length === 2'));
  assert.equal(await note(), '');
  await wait(LATE);
  await click(at, 2, pressed + 0.2);
  await until(async () => /no ha contado/.test(await note()), 'el aviso');
  assert.equal(await run('return document.activeElement.closest(".decision-note")'), null, 'no se lleva el foco');
  assert.equal((await calls()).length, 1);
  // El sistema aún cuenta los siguientes como parte del mismo doble clic.
  for (const [i, count] of [3, 4].entries()) {
    await wait(1500);
    await click(at, count);
    await until(async () => (await calls()).length === i + 2, `clic ${count}`);
  }
});

browserTest('una petición que aparece bajo el puntero no se responde con el clic que ya iba', async () => {
  await open('chat');
  await run('window.__decisions.permissions("low")');
  const at = await settledSpot('Permitir');
  await run('window.__decisions.permissions()');
  await until(() => run('return !document.querySelector("section.question")'));
  await cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', ...at });
  await wait(700);
  await run('window.__decisions.permissions("high", "low")');
  const shown = now();
  await until(async () => { const next = await spot('Permitir'); return next && Math.hypot(next.x - at.x, next.y - at.y) < 8; }, 'bajo el puntero');
  await wait(LATE);
  await click(at, 1, shown + 0.1);
  await wait(100);
  assert.deepEqual(await calls(), []);
  await wait(600);
  await click(at);
  await until(async () => (await calls()).length === 1, 'vista, se decide');
});

browserTest('en «Te necesita», la misma tecla dos veces seguidas decide una', async () => {
  await open('inbox');
  for (const [kind, call] of [['question', 'Sí'], ['proposal', 'acceptProfileProposal']] as const) {
    await run(`window.__decisions.inbox(${JSON.stringify(kind)})`);
    await until(() => run('return document.querySelectorAll(".list > .item:not([data-leaving])").length === 2'), kind);
    await wait(600);
    await run('document.querySelector("ul.list").focus()');
    const letter = kind === 'question' ? '1' : 'a';
    const press = async (timestamp?: number) => { for (const type of ['keyDown', 'keyUp']) await cdp('Input.dispatchKeyEvent', { type, key: letter, text: type === 'keyDown' ? letter : undefined, timestamp }); };
    const pressed = now();
    await press(pressed);
    await until(() => run('return document.querySelectorAll(".list > .item:not([data-leaving])").length === 1'), `${kind}: la siguiente`);
    await wait(LATE);
    await press(pressed + 0.2);
    await wait(100);
    assert.deepEqual(await calls(), [`${call}:${kind}-1`]);
    assert.match(await note(), /no ha contado/);
    await wait(600);
    await press();
    await until(async () => (await calls()).length === 2, `${kind}: pasada la espera`);
  }
});

browserTest('en «Te necesita», con la app atascada cuenta cuándo se pulsó la tecla', async () => {
  await open('inbox');
  await run('window.__decisions.inbox("proposal")');
  await until(() => run('return document.querySelectorAll(".list > .item:not([data-leaving])").length === 2'));
  await wait(600);
  await run('document.querySelector("ul.list").focus()');
  const press = async (timestamp: number) => { for (const type of ['keyDown', 'keyUp']) await cdp('Input.dispatchKeyEvent', { type, key: 'a', text: type === 'keyDown' ? 'a' : undefined, timestamp }); };
  const pressed = now();
  await press(pressed);
  await wait(800);
  // Se atiende tarde, pero se pulsó enseguida.
  await press(pressed + 0.2);
  await wait(150);
  assert.deepEqual(await calls(), ['acceptProfileProposal:proposal-1']);
});

browserTest('la confirmación identifica repositorio y versión solo para la lectura vigente', async () => {
  await open('inbox');
  await run('window.__decisions.inbox("pr")');
  await until(() => run('return document.querySelector("button.merge")?.getAttribute("aria-disabled") === "false"'));
  await click((await spot('Fusionar'))!);
  await until(() => run('return !!document.querySelector(".ask")'));
  const confirmation = () => run('return document.querySelector(".ask")?.innerText');
  const first = await confirmation();
  assert.match(first, /repositorio o\/r/);
  assert.match(first, /abc1234/);
  assert.match(first, /el servicio no está identificado/);
  await run('window.__decisions.movePrHead()');
  await until(async () => (await confirmation())?.includes('def5678'));
  const moved = await confirmation();
  assert.match(moved, /repositorio desconocido/);
  assert.doesNotMatch(moved, /o\/r|abc1234/);
  assert.equal(await run('return document.querySelector("button.merge")?.getAttribute("aria-disabled")'), 'true');
});

browserTest('una nueva cabecera sustituye la tarjeta y exige una nueva confirmación', async () => {
  await open('inbox');
  await run('window.__decisions.inbox("pr")');
  await until(() => run('return document.querySelector("button.merge")?.getAttribute("aria-disabled") === "false"'));
  await click((await spot('Fusionar'))!);
  await until(() => run('return !!document.querySelector(".ask")'));
  await run('window.__decisions.replacePrHead()');
  await until(() => run('return window.__decisions.readinessWaiting() && !!document.querySelector(\'[data-attention-key="pr_ready:t:def5678"]\')'));
  const card = '[data-attention-key="pr_ready:t:def5678"]';
  assert.equal(await run(`return !!document.querySelector('${card} .ask')`), false);
  assert.equal(await run(`return document.querySelector('${card} button.merge')?.getAttribute('aria-disabled')`), 'true');
  assert.deepEqual(await calls(), []);
  await run('window.__decisions.releaseReadiness()');
  await until(() => run(`return document.querySelector('${card} button.merge')?.getAttribute('aria-disabled') === 'false'`));
  assert.equal(await run(`return !!document.querySelector('${card} .ask')`), false);
  assert.deepEqual(await calls(), []);
  await wait(LATE);
  await click(await settledSpot('Fusionar'));
  await until(() => run(`return document.querySelector('${card} .ask')?.innerText.includes('def5678')`));
  assert.deepEqual(await calls(), []);
});

browserTest('un doble clic en «Fusionar» no confirma la fusión', async () => {
  await open('inbox');
  for (const [clickCount, pause] of [[2, 0.05], [1, 0.2]]) {
    await run('window.__decisions.inbox("pr")');
    await until(() => run('return document.querySelector("button.merge")?.getAttribute("aria-disabled") === "false"'));
    await wait(600);
    const pressed = now();
    await click((await spot('Fusionar'))!, 1, pressed);
    await until(() => spot('Sí, fusionar'));
    await wait(LATE);
    await click((await spot('Sí, fusionar'))!, clickCount, pressed + pause);
    await wait(100);
    assert.deepEqual(await calls(), [], `segundo clic a los ${pause} s`);
    if (clickCount === 2) await click((await spot('Cancelar'))!);
  }
  await wait(600);
  await click((await spot('Sí, fusionar'))!);
  await until(async () => (await calls()).length === 1);
  assert.deepEqual(await calls(), ['approveMerge:t']);
});

browserTest('si una decisión falla, el aviso no mueve los botones y el siguiente clic la repite', async () => {
  for (const [view, show, label, alert] of [
    ['chat', 'permissions("low")', 'Permitir', 'section.question [role=alert]'],
    ['chat', 'yesNo()', 'No', 'section.question [role=alert]'],
    ['chat', 'secret()', 'Guardar', 'section.question [role=alert]'],
    ['inbox', 'inbox("proposal")', 'Aceptar', '.inbox .detail [role=alert]'],
    ['inbox', 'inbox("question")', 'Sí', '.inbox .detail [role=alert]'],
  ] as const) {
    const where = `${view} ${show}`;
    await open(view);
    await run(`window.__decisions.${show}; window.__decisions.failing(true)`);
    await until(() => spot(label), where);
    if (label === 'Guardar') await run(`const i = document.querySelector('.secret input'); i.value = 'valor-de-prueba-largo'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
    await wait(700);
    const at = (await spot(label))!;
    // Se mira en cada fotograma: tampoco vale que se vaya y vuelva.
    await run(`const button = [...document.querySelectorAll('button')].filter((b) => b.offsetWidth && b.textContent.trim().replace(/^\\d /, '').startsWith(${JSON.stringify(label)})).at(-1);
      const top = button.getBoundingClientRect().top; window.__moved = 0;
      const look = () => { if (!button.isConnected) window.__moved = 999; else window.__moved = Math.max(window.__moved, Math.abs(button.getBoundingClientRect().top - top)); window.__look = requestAnimationFrame(look); }; look();`);
    await click(at);
    await until(() => run(`return document.querySelector('${alert}')?.textContent.length > 20`), `${where}: aviso`);
    await wait(600);
    assert.ok(await run('cancelAnimationFrame(window.__look); return window.__moved') < 3, `${where}: se mueve ${await run('return window.__moved')} px`);
    const box = await run(`const r = document.querySelector('${alert}').getBoundingClientRect(); return [r.top >= 0, r.bottom <= innerHeight, r.height > 10]`);
    assert.deepEqual(box, [true, true, true], `${where}: el aviso se ve entero`);
    await click(at);
    await until(async () => (await calls()).length === 2, `${where}: el segundo clic llega`);
  }
});

browserTest('las pruebas de un PR se abren con el teclado, caben en una ventana estrecha y son de su versión', async () => {
  const key = (name: string, windowsVirtualKeyCode: number) => (async () => {
    for (const type of ['rawKeyDown', 'keyUp']) await cdp('Input.dispatchKeyEvent', { type, key: name, code: name, windowsVirtualKeyCode });
  })();
  const show = async (own: boolean) => {
    await open('bandeja');
    await run(`window.__decisions.evidence(${own}); window.__decisions.inbox("pr")`);
    await until(() => run('return document.querySelector("button.merge")?.getAttribute("aria-disabled") === "false"'), 'el PR leído');
  };
  try {
    for (const width of [360, 1000]) {
      await cdp('Emulation.setDeviceMetricsOverride', { width, height: 740, deviceScaleFactor: 1, mobile: false });
      await show(true);
      for (const [name, text] of [['more-checks', 'nnnn'], ['test-evidence', 'Falta Chromium']] as const) {
        const focused = () => run(`return document.activeElement?.matches('details.${name} > summary') ?? false`);
        for (let i = 0; i < 40 && !(await focused()); i += 1) await key('Tab', 9);
        assert.ok(await focused(), `${width}: el tabulador llega a ${name}`);
        await enter(); await release();
        await until(() => run(`return document.querySelector('details.${name}').open`), `${width}: Intro abre ${name}`);
        assert.ok(await run(`return document.querySelector('details.${name}').innerText.includes(${JSON.stringify(text)})`), name);
      }
      const report = await run('return document.querySelector("details.test-evidence").innerText');
      for (const text of ['abc1234', 'intento 2', '41 superadas', '1 omitidas', 'captura.png', 'caducado', 'Imagen']) assert.ok(report.includes(text), text);
      const wide = await run(`const card = document.querySelector('[data-card]'), r = card.getBoundingClientRect();
        return [...card.querySelectorAll('.boxes *')].filter((el) => { const o = el.getBoundingClientRect(); return o.width && (o.right > r.right + 1 || o.left < r.left - 1); }).map((el) => el.className || el.tagName);`);
      assert.deepEqual(wide, [], `${width}: nada se sale de la tarjeta`);
      await run('document.querySelector("details.test-evidence").scrollIntoView({ block: "center" })');
      await capture(`pruebas-pr-${width}`);
      assert.deepEqual(await calls(), [], 'mirar las pruebas no decide nada');
    }
    // Un informe de otra versión no se enseña como si fuera de esta.
    await show(false);
    assert.ok(await run('return !document.querySelector("details.test-evidence") && document.querySelector("p.test-evidence").innerText.includes("Sin detalle")'));
  } finally {
    await cdp('Emulation.clearDeviceMetricsOverride', {});
  }
});

browserTest('el aviso de error recoge su clic y no tapa lo que decide otra petición', async () => {
  const size = (width: number, height: number) => cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
  try {
    for (const [width, height, view, show, label] of [
      [360, 740, 'chat', 'permissions("high", "high")', 'Permitir'],
      [1000, 900, 'chat', 'permissions("high", "high")', 'Permitir'],
      [360, 740, 'chat', 'yesNo()', 'Sí'],
      [480, 520, 'bandeja', 'inbox("draft")', 'Enviar'],
      [480, 520, 'bandeja', 'inbox("question")', 'Sí'],
      [1000, 900, 'bandeja', 'inbox("proposal")', 'Aceptar'],
      [480, 520, 'bandeja', 'inbox("pr")', 'Fusionar'],
      [360, 740, 'inbox', 'inbox("draft")', 'Enviar'],
    ] as const) {
      const where = `${view} ${show} a ${width} px`;
      await size(width, height);
      await open(view);
      await run(`window.__decisions.${show}; window.__decisions.failing(true)`);
      await until(() => spot(label), where);
      if (label === 'Fusionar') {
        await until(() => run('return document.querySelector("button.merge")?.getAttribute("aria-disabled") === "false"'));
        await run('document.querySelector("button.merge").scrollIntoView({ block: "end" })');
        await wait(700);
        await click((await spot(label))!);
        await until(() => spot('Sí, fusionar'));
      } else await run(`[...document.querySelectorAll('button')].filter((b) => b.offsetWidth && b.textContent.trim().replace(/^\\d /, '').startsWith(${JSON.stringify(label)})).at(-1).scrollIntoView({ block: 'nearest' })`);
      await wait(700);
      await click((await spot(label === 'Fusionar' ? 'Sí, fusionar' : label))!);
      await until(() => run('return !!document.querySelector(".decision-failure")'), `${where}: aviso`);
      await wait(600);
      const seen = await run(`const box = document.querySelector('.decision-failure'), r = box.getBoundingClientRect();
        // Con riesgo cuelga por debajo y puede quedar encima de «Otra respuesta», de su propia tarjeta.
        const own = box.matches('.below') ? box.closest('[data-decision]') : null;
        const over = [...document.querySelectorAll('[data-decision] button')].filter((b) => !box.contains(b) && !b.matches('.main, .review, [aria-expanded]') && !(own?.contains(b) && b.closest('form'))).filter((b) => {
          const o = b.getBoundingClientRect(); return o.width && o.left < r.right && o.right > r.left && o.top < r.bottom && o.bottom > r.top; }).map((b) => b.textContent.trim());
        let holes = 0;
        for (let x = r.left + 6; x < r.right - 6; x += 12) for (let y = r.top + 6; y < r.bottom - 6; y += 6) if (!box.contains(document.elementFromPoint(x, y))) holes += 1;
        return { over, holes, inside: r.top >= 0 && r.bottom <= innerHeight && r.left >= 0 && r.right <= innerWidth, height: r.height, x: r.x + r.width / 2, y: r.y + r.height / 2 };`);
      await capture(`error-${view}-${show.replace(/\W+/g, '-')}${width}`);
      assert.deepEqual([seen.over, seen.holes, seen.inside, seen.height >= 40], [[], 0, true, true], where);
      await click({ x: seen.x, y: seen.y });
      await wait(100);
      assert.equal((await calls()).length, 1, `${where}: pulsar el aviso no decide nada`);
      // Se puede quitar de en medio para leer lo que hay debajo.
      await run(`document.querySelector('.decision-failure button').click()`);
      await until(() => run('return !document.querySelector(".decision-failure")'), `${where}: se cierra`);
      assert.equal((await calls()).length, 1);
    }
  } finally {
    await cdp('Emulation.clearDeviceMetricsOverride', {});
  }
});

browserTest('con riesgo alto o sin clasificar, el aviso de error no tapa la orden exacta', async () => {
  const size = (width: number, height: number) => cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
  try {
    for (const [width, height, view, show, under] of [
      [1000, 900, 'chat', 'grantable("high", "high")', true],
      [360, 740, 'chat', 'grantable("high", "high")', true],
      [360, 740, 'chat', 'permissions("otro")', true],
      [1000, 900, 'chat', 'permissions("medium")', false],
      [1000, 900, 'bandeja', 'approvals("high", "high")', true],
      [480, 700, 'bandeja', 'approvals("otro", "high")', true],
      // Sin casilla de texto debajo (#1767) no hay hueco bajo los botones: se recoloca, sin tapar nada.
      [360, 740, 'inbox', 'approvals("high")', 'recolocado'],
    ] as const) {
      const where = `${view} ${show} a ${width} px`;
      await size(width, height);
      await open(view);
      await run(`window.__decisions.${show}; window.__decisions.failing(true)`);
      await until(() => spot('Permitir'), where);
      await wait(700);
      // El primero: por debajo tiene a la petición siguiente.
      await run(`window.__button = [...document.querySelectorAll('button')].find((b) => b.textContent.trim().replace(/^\\d /, '').startsWith('Permitir'));
        window.__button.scrollIntoView({ block: 'center' })`);
      await wait(100);
      const at = await run('const r = window.__button.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2 }');
      await click(at);
      await until(() => run('return !!document.querySelector(".decision-failure")'), `${where}: aviso`);
      await wait(600);
      await capture(`orden-${view}-${show.replace(/\W+/g, '-')}${width}`);
      const seen = await run(`const box = document.querySelector('.decision-failure'), r = box.getBoundingClientRect(), b = window.__button.getBoundingClientRect();
        const hits = (el) => { const o = el.getBoundingClientRect(); return o.width && o.left < r.right && o.right > r.left && o.top < r.bottom && o.bottom > r.top; };
        const mine = box.closest('[data-decision]');
        return { order: [...document.querySelectorAll('[data-decision] pre')].filter(hits).length, under: r.top >= b.bottom, moved: Math.abs(b.y + b.height / 2 - ${at.y}),
          others: [...document.querySelectorAll('[data-decision] :is(button, input)')].filter((el) => !box.contains(el) && !el.matches('.main') && !(mine.contains(el) && el.closest('form')) && hits(el)).length,
          seen: r.top >= 0 && r.bottom <= innerHeight && r.height >= 44 && box.contains(document.elementFromPoint(r.x + r.width / 2, r.bottom - 4)) };`);
      assert.deepEqual({ ...seen, moved: seen.moved < 3 }, { order: under ? 0 : seen.order, under: under === true, moved: true, others: 0, seen: true }, where);
    }
  } finally {
    await cdp('Emulation.clearDeviceMetricsOverride', {});
  }
});

browserTest('en el panel estrecho y desplazado, el error de algo que ya no está se ve igual', async () => {
  try {
    await cdp('Emulation.setDeviceMetricsOverride', { width: 360, height: 520, deviceScaleFactor: 1, mobile: false });
    await open('inbox');
    await run('window.__decisions.inbox("draft"); window.__decisions.resolvedElsewhere()');
    await until(() => spot('Enviar'));
    await run(`[...document.querySelectorAll('button')].find((b) => b.offsetWidth && b.textContent.trim() === 'Enviar').scrollIntoView({ block: 'end' })`);
    await wait(700);
    await click((await spot('Enviar'))!);
    await until(() => run('return !!document.querySelector(".decision-failure")'), 'el aviso');
    const seen = () => run(`const box = document.querySelector('.decision-failure'), r = box.getBoundingClientRect(), top = document.querySelector('.inbox').getBoundingClientRect().top;
      const over = [...document.querySelectorAll('[data-decision] :is(button, input, textarea)')].filter((el) => !box.contains(el) && !el.matches('.main')).filter((el) => {
        const o = el.getBoundingClientRect(); return o.width && o.top < r.bottom && o.bottom > r.top; }).length;
      return { scrolled: top < -60, over, inside: r.top >= 0 && r.bottom <= innerHeight, there: box.contains(document.elementFromPoint(r.x + 20, r.y + r.height / 2)) }`);
    await wait(600);
    await capture('panel-desplazado');
    // Se mira tal como queda y también en lo más bajo del panel.
    assert.deepEqual({ ...(await seen()), scrolled: true }, { scrolled: true, over: 0, inside: true, there: true });
    await run('const view = document.querySelector(".inbox").parentElement.parentElement; view.scrollTop = view.scrollHeight');
    await wait(150);
    await capture('panel-abajo');
    assert.deepEqual(await seen(), { scrolled: true, over: 0, inside: true, there: true });
  } finally {
    await cdp('Emulation.clearDeviceMetricsOverride', {});
  }
});

browserTest('«Pedirle ideas» no borra una respuesta a medias', async () => {
  await open('panel');
  await run('window.__decisions.quote()');
  await until(() => spot('Pedirle ideas'));
  await click((await spot('Pedirle ideas'))!);
  await wait(100);
  const draft = await run('return window.__decisions.draft()');
  assert.equal(draft.replyTo, 'm3');
  assert.equal(draft.text, '');
});

browserTest('cambiar la forma conserva lo que lleva puesto y elegir otro rasgo es un cambio', async () => {
  await open('editor');
  const pick = (name: string, value: string) => run(`document.querySelector('input[name="mascot-${name}"][value="${value}"]').click()`);
  const state = () => run('return document.body.innerText.includes("Todo guardado") ? "guardado" : document.body.innerText.includes("Tienes cambios sin guardar") ? "cambios" : ""');
  await until(async () => (await state()) === 'guardado');
  assert.equal(await run('return document.querySelector("input[name=mascot-accessory]:checked").value'), 'headset');
  await pick('accessory', 'glasses');
  await until(async () => (await state()) === 'cambios', 'el aviso de cambios');
  await pick('accessory', 'headset');
  await until(async () => (await state()) === 'guardado');
  await pick('kind', 'nube');
  await run('document.querySelector("button[type=submit]").click()');
  await until(() => run('return !!window.__saved'));
  const { mascot } = await run('return window.__saved');
  assert.equal(mascot.kind, 'nube');
  assert.equal(mascot.accessory, 'headset');
});

browserTest('la copia que se despide no lleva nada de lo escrito', async () => {
  await open('despedida');
  await run(`const fields = document.querySelectorAll('#secretos :is(input, textarea)');
    fields.forEach((field, i) => { field.value = 'clave-secreta-' + i; });
    window.__decisions.farewell()`);
  assert.deepEqual(await run(`const copy = document.querySelector('.farewell');
    return [[...copy.querySelectorAll('input, textarea')].map((field) => field.value), copy.outerHTML.includes('clave-secreta')]`), [['', '', ''], false]);
});
