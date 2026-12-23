// Diapositivas aprobadas (#925) con el componente real y datos ficticios: aprobar, ver qué cambió después, volver, lo que
// avisa una propuesta del bot, exportar solo lo aprobado y una secuencia al azar.
// Con OMABOT_APPROVED_CAPTURES=<carpeta> guarda capturas en las tres pieles, un tema claro y a 480 px.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { createServer as createNetServer, type AddressInfo } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const TAB = '\uE004';
const ENTER = '\uE007';
const KEY = 'omabot.presentation-draft.canal-presentacion-fake';
const IDS = ['slide-intro', 'slide-results', 'slide-explanation', 'slide-proposals', 'slide-decision'];

test('Diapositivas aprobadas', { timeout: 300_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_APPROVED_CAPTURES;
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
    const open = async (query = '', width = 1180, height = 900, keep = false) => {
      await cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
      const url = `http://127.0.0.1:${appPort}/tests/fixtures/presentation-draft.html?${query}`;
      if (!keep) { await command('POST', '/url', { url }); await run('localStorage.clear(); window.onbeforeunload = null'); }
      await command('POST', '/url', { url });
      await until(() => run(`return document.querySelector('article')`), 'presentación');
      await run(`window.__files = []; URL.createObjectURL = (blob) => { window.__files.push({ blob }); return 'blob:prueba'; }; URL.revokeObjectURL = () => {};
        HTMLAnchorElement.prototype.click = function () { window.__files.at(-1).name = this.download; };`);
    };
    const click = (label: string) => until(() => run(`const b = [...document.querySelectorAll('button')].find((b) => !b.disabled && (b.getAttribute('aria-label') ?? b.textContent).trim().startsWith(arguments[0])); b?.click(); return !!b`, label), label);
    const text = (selector: string) => run<string>(`return document.querySelector(arguments[0])?.textContent.replace(/\\s+/g, ' ').trim() ?? ''`, selector);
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

    const field = (id: string, label = 1) => `article[data-slide="${id}"] .fields label:nth-of-type(${label}) :is(input, textarea)`;
    const value = (selector: string) => run<string>(`return document.querySelector(arguments[0]).value`, selector);
    const row = (id: string) => run<string>(`return document.querySelector('[data-approval="' + arguments[0] + '"]')?.textContent.replace(/\\s+/g, ' ').trim() ?? ''`, id);
    const states = () => run<string[]>(`return [...document.querySelectorAll('.strip button')].map((b) => document.getElementById(b.getAttribute('aria-describedby'))?.textContent ?? '')`);
    const saved = () => run<{ slides: any[]; approved?: { slide: any }[] }>(`return JSON.parse(localStorage.getItem(arguments[0]))`, KEY);
    const files = () => run<{ name: string; text: string }[]>(`return Promise.all(window.__files.map(async ({ blob, name }) => ({ name, text: await blob.text() })))`);
    const approve = async (...ids: string[]) => {
      for (const id of ids) {
        await breathe();
        await run(`document.querySelector('[data-approval="' + arguments[0] + '"] .acts button').click()`, id);
        await until(async () => (await row(id)).startsWith('Aprobada'), `aprobada ${id}`);
      }
    };
    const top = () => run(`document.querySelector('.presentation').parentElement.scrollTop = 0`);
    const show = (selector: string) => run(`document.querySelector(arguments[0]).scrollIntoView({ block: 'center' })`, selector);
    /** El bot rehace las dos primeras y quita la tercera. */
    const propose = async () => {
      await click('Enviar revisión al chat');
      await until(() => run(`return window.__presentationDraftTest.calls.length === 1`), 'enviada');
      await run(`const { slides } = JSON.parse(window.__presentationDraftTest.calls[0].text); slides[0].title = 'Resultados del trimestre'; slides[1].elements[0].text = 'CTR: 4,2 % · Conversión por clic: 11 %'; slides.splice(2, 1); slides[2].title = 'Próximos pasos';
        window.__presentationDraftTest.reply('\`\`\`json\\n' + JSON.stringify({ slides }) + '\\n\`\`\`');`);
      await click('Traer respuesta del bot');
      await until(async () => (await boxes()).length === 4, 'propuesta');
    };

    await t.test('se aprueba con el teclado, y ni el doble clic ni un segundo Intro la retiran', async () => {
      await open();
      assert.deepEqual(await states(), IDS.map(() => 'Sin aprobar'));
      assert.match(await text('.summary'), /Ninguna aprobada todavía/);
      await run(`document.querySelector('[data-approval="slide-intro"]').focus()`);
      await press(TAB);
      assert.equal(await focused(), 'Aprobar la diapositiva 1: Objetivo');
      await press(ENTER);
      await until(async () => (await states())[0] === 'Aprobada', 'aprobada');
      assert.equal(await focused(), 'Aprobación de la diapositiva 1: Objetivo. Aprobada', 'el foco va al bloque, no al botón que la retira');
      await press(TAB);
      await press(ENTER);
      assert.equal((await states())[0], 'Aprobada', 'un segundo Intro seguido no la retira');
      assert.match(await text('.summary [role="status"]'), /Aprobada la diapositiva 1: Objetivo/);
      const at = await run(`const b = document.querySelector('[data-approval="slide-results"] button'); b.scrollIntoView({ block: 'center' }); const r = b.getBoundingClientRect(); return { x: Math.round(r.x + r.width / 2), y: Math.round(r.y + r.height / 2) }`);
      await breathe();
      await command('POST', '/actions', { actions: [{ type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' }, actions: [{ type: 'pointerMove', duration: 0, ...at }, { type: 'pause', duration: 50 },
        ...[0, 1, 2].flatMap(() => [{ type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 }, { type: 'pause', duration: 70 }])] }] });
      assert.equal((await states())[1], 'Aprobada');
      assert.equal((await saved()).approved?.length, 2);
      await breathe();
      await click('Deshacer');
      await until(async () => (await states())[1] === 'Sin aprobar', 'deshecho');
      assert.equal((await states())[0], 'Aprobada');
    });

    await t.test('lo que cambia después se ve, y se aprueba lo nuevo o se vuelve a lo aprobado', async () => {
      await open();
      await approve('slide-intro', 'slide-results');
      const kept = (await saved()).approved;
      await type(field('slide-results', 2), 'CTR: 9 %');
      await until(async () => (await states())[1] === 'Cambió después de aprobarla', 'cambiada');
      assert.match(await row('slide-results'), /Alcance ?Aprobado: CTR: 4 %.*Ahora: CTR: 9 %/);
      assert.match(await text('.summary'), /2 de 5 aprobadas 1 ha cambiado después/);
      assert.deepEqual((await saved()).approved, kept, 'lo aprobado no se mueve');
      await breathe();
      await show('[data-approval="slide-results"]');
      await shoot('cambio-noche');
      await click('Volver a la versión aprobada de la diapositiva 2');
      await until(async () => (await value(field('slide-results', 2))).startsWith('CTR: 4 %'), 'de vuelta');
      assert.equal((await states())[1], 'Aprobada');
      await breathe();
      await click('Deshacer');
      await until(async () => await value(field('slide-results', 2)) === 'CTR: 9 %', 'lo escrito no se pierde al volver atrás');
      await breathe();
      await click('Aprobar la versión nueva de la diapositiva 2');
      await until(async () => (await states())[1] === 'Aprobada', 'aprobada la nueva');
      await click('Reordenar diapositivas');
      await until(async () => (await states())[4] === 'Aprobada', 'la aprobación viaja con su diapositiva');
      assert.deepEqual(await states(), ['Sin aprobar', 'Sin aprobar', 'Sin aprobar', 'Aprobada', 'Aprobada']);
      await open('', 1180, 900, true);
      assert.deepEqual(await states(), ['Sin aprobar', 'Sin aprobar', 'Sin aprobar', 'Aprobada', 'Aprobada'], 'al reabrir, igual');
    });

    await t.test('una propuesta dice antes qué aprobadas toca, y lo aprobado se conserva', async () => {
      await open();
      await approve('slide-intro', 'slide-results', 'slide-explanation');
      const kept = (await saved()).approved;
      await propose();
      assert.match(await run(`return window.__presentationDraftTest.calls[0].text`), /"approved_slides"/);
      assert.match(await text('[data-change="1"]'), /Cambia una diapositiva aprobada/);
      assert.match(await text('[data-change="3"]'), /Se quita esta diapositiva.*Cambia una diapositiva aprobada/);
      assert.doesNotMatch(await text('[data-change="4"]'), /aprobada/);
      await shoot('propuesta-noche');
      await breathe();
      await click('Aceptar todo');
      await until(() => run(`return document.querySelector('.confirm')`), 'pregunta');
      assert.match(await text('.confirm'), /Cambia 3 diapositivas que tienes aprobadas: 1, «Objetivo»; 2, «Resultados»; 3, «Explicación»\./);
      await shoot('aceptar-todo');
      await breathe();
      await click('Sí, aceptar 4 cambios');
      await until(async () => (await boxes()).length === 0, 'aplicados');
      assert.deepEqual((await saved()).approved, kept);
      assert.deepEqual(await states(), ['Cambió después de aprobarla', 'Cambió después de aprobarla', 'Sin aprobar', 'Sin aprobar']);
      assert.match(await text('.summary'), /«Explicación» estaba aprobada y ya no está/);
      await top();
      await shoot('quitada-noche');
      await approve('slide-proposals', 'slide-decision');
      await click('Exportar lo aprobado');
      assert.match(await text('.refused'), /No se ha exportado\. Decide antes si lo aprobado que ya no está/);
      assert.equal((await files()).length, 0);
      await breathe();
      await click('Recuperar la diapositiva aprobada: Explicación');
      await until(() => run(`return document.querySelectorAll('article')[2].dataset.slide === 'slide-explanation'`), 'en su sitio');
      assert.equal(await focused(), 'Aprobación de la diapositiva 3: Explicación. Aprobada');
    });

    await t.test('«Exportar lo aprobado» se niega y dice cuáles faltan; después, solo lleva lo aprobado', async () => {
      await open();
      await click('Exportar lo aprobado');
      assert.match(await text('.refused'), /No se ha exportado\. Faltan 5 por aprobar/);
      await approve(...IDS.filter((id) => id !== 'slide-proposals'));
      await click('Exportar lo aprobado');
      assert.match(await text('.refused'), /Falta por aprobar: ?4\. Propuestas/);
      assert.equal((await files()).length, 0);
      await top();
      await shoot('falta-noche');
      await click('4. Propuestas');
      await until(async () => await focused() === 'Aprobación de la diapositiva 4: Propuestas. Sin aprobar', 'lleva a ella');
      await approve('slide-proposals');
      assert.equal(await text('.refused'), '');
      await type(field('slide-intro'), 'Título sin aprobar');
      await click('Exportar lo aprobado');
      const [first] = await files();
      assert.equal(first.name, 'resultados-campana-ejemplo-aprobada.pptx');
      assert.match(first.text, /Objetivo/);
      assert.doesNotMatch(first.text, /Título sin aprobar/);
      assert.match(await text('.summary [role="status"]'), /5 diapositivas aprobadas.*En esta va la versión aprobada.*1, «Título sin aprobar»/);
      await top();
      await shoot('exportada-noche');
      if (captures) await writeFile(path.join(captures, 'aprobada.pptx'), Buffer.from(await run<string>(`return window.__files[0].blob.arrayBuffer().then((data) => btoa([...new Uint8Array(data)].map((byte) => String.fromCharCode(byte)).join('')))`), 'base64'));
      await click('Descargar PPTX editable');
      const full = (await files())[1];
      assert.equal(full.name, 'resultados-campana-ejemplo.pptx');
      assert.match(full.text, /Título sin aprobar/);
      assert.match(await text('.summary [role="status"]'), /borrador completo.*una diapositiva no está aprobada así/);
    });

    await t.test('otro diseño, la versión anterior de la aplicación y un equipo sin sitio', async () => {
      await open();
      await approve('slide-intro');
      // Como lo dejaría la versión anterior: sin lo aprobado y con otro título.
      const leave = `window.addEventListener('beforeunload', (event) => event.stopImmediatePropagation(), true); window.addEventListener('pagehide', (event) => event.stopImmediatePropagation(), true);`;
      await run(`${leave} const draft = JSON.parse(localStorage.getItem(arguments[0])); delete draft.approved; draft.slides[0].title = 'Con la anterior'; localStorage.setItem(arguments[0], JSON.stringify(draft))`, KEY);
      await open('', 1180, 900, true);
      assert.equal(await value(field('slide-intro')), 'Con la anterior');
      assert.equal((await states())[0], 'Cambió después de aprobarla');
      await breathe();
      await click('Volver a la versión aprobada de la diapositiva 1');
      await until(async () => await value(field('slide-intro')) === 'Objetivo', 'recuperada');
      await run(`${leave} const draft = JSON.parse(localStorage.getItem(arguments[0])); draft.approved[0].look = 'otro'; localStorage.setItem(arguments[0], JSON.stringify(draft))`, KEY);
      await open('', 1180, 900, true);
      assert.equal((await states())[0], 'Aprobada', 'otro diseño no quita la aprobación');
      assert.match(await row('slide-intro'), /El diseño de las presentaciones ha cambiado/);
      await run(`let size = 1 << 21; for (let i = 0; size > 0; i++) { try { localStorage.setItem('relleno' + i, 'r'.repeat(size)); } catch { size >>= 1; } }`);
      await approve('slide-results', 'slide-explanation');
      await until(() => run(`return document.body.textContent.includes('Este borrador no se está guardando.')`), 'aviso de que no cabe');
      await click('Cerrar');
      assert.match(await text('.presentation'), /No se ha cerrado/);
      await run(`Object.keys(localStorage).filter((name) => name.startsWith('relleno')).forEach((name) => localStorage.removeItem(name)); window.dispatchEvent(new Event('focus'))`);
      await until(async () => (await saved()).approved?.length === 3, 'se guarda en cuanto hay sitio');
    });

    await t.test('al azar, con el editor de verdad: lo aprobado no se pierde ni cambia', async () => {
      const seed = Number(process.env.OMABOT_APPROVED_SEED ?? 925);
      let state = seed;
      const pick = (below: number) => { state = (Math.imul(state, 1103515245) + 12345) >>> 0; return (state >>> 8) % below; };
      await open();
      const truth = new Map<string, unknown>();
      let undo: Map<string, unknown> | undefined;
      const log: string[] = [];
      /** Pulsa el botón de lo aprobado que toque, saltándose la espera entre decisiones. */
      const tap = async (selector: string) => { await breathe(); return run<boolean>(`const b = document.querySelector(arguments[0]); b?.click(); return !!b`, selector); };
      for (let step = 0; step < 60; step += 1) {
        const present = await run<string[]>(`return [...document.querySelectorAll('article:not(.proposed)')].map((el) => el.dataset.slide)`);
        const id = present[pick(present.length)];
        const op = ['edit', 'edit', 'reorder', 'propose', 'accept', 'accept', 'reject', 'undo', 'reopen', 'approve', 'approve', 'approve', 'back', 'withdraw'][pick(14)];
        log.push(`${op} ${id}`);
        const before = new Map(truth);
        const at = `[data-approval="${id}"]`;
        if (op === 'edit') { await type(field(id, pick(2) + 1), `Texto ${step}`); undo = undefined; }
        else if (op === 'reorder') { await click('Reordenar diapositivas'); undo = undefined; }
        else if (op === 'propose') {
          const slides = structuredClone((await saved())?.slides ?? []);
          if (slides.length < 2) continue;
          slides[pick(slides.length)].title = `Del bot ${step}`;
          if (slides.length > 3) slides.splice(pick(slides.length), 1);
          slides.push({ id: `nueva-${step}`, title: 'Nueva', elements: [{ id: 'a', text: 'Punto' }], notes: '' });
          await type('#slides-proposal', JSON.stringify({ slides }));
          await click('Revisar propuesta');
          undo = undefined;
        } else if (op === 'accept' || op === 'reject') { if (await tap(`.change-box button.${op === 'accept' ? 'yes' : 'no'}`)) undo = before; }
        else if (op === 'undo') {
          const had = await run<boolean>(`return [...document.querySelectorAll('.presentation button')].some((b) => b.textContent.trim() === 'Deshacer')`);
          assert.ok(!had || undo, `no se ofrece deshacer algo que ya no es lo último: ${log.join(', ')}`);
          if (had) { await breathe(); await click('Deshacer'); truth.clear(); for (const [key, item] of undo!) truth.set(key, item); undo = undefined; }
        } else if (op === 'reopen') { await click('Cerrar'); await click('Volver a abrir'); await until(() => run(`return document.querySelector('article')`), 'reabierta'); undo = undefined; }
        else if (op === 'approve') {
          if (await tap(`${at}:is(.none, .changed) .btn:is(.primary, :not(.quiet)):not([aria-label^="Volver"])`)) {
            const slide = await run(`const el = document.querySelector('article[data-slide="' + arguments[0] + '"]'); return { id: arguments[0], title: el.querySelector('.fields input').value, notes: el.querySelector('.fields textarea').value }`, id);
            truth.set(id, slide);
            undo = before;
          }
        } else if (op === 'back') { if (await tap(`${at} [aria-label^="Volver a la versión aprobada"]`)) undo = before; }
        else if (await tap(`${at} [aria-label^="Quitar la aprobación"]`)) { truth.delete(id); undo = before; }
        await wait(20);
        const held = new Map(((await saved())?.approved ?? []).map(({ slide }) => [slide.id, { id: slide.id, title: slide.title, notes: slide.notes }]));
        assert.deepEqual(held, truth, `semilla ${seed}, paso ${step}: ${log.join(', ')}`);
      }
      t.diagnostic(`semilla ${seed}: 60 pasos, ${truth.size} aprobadas al final`);
    });

    await t.test('las pieles, el tema claro, 480 px, lector de pantalla y movimiento reducido', async () => {
      const axe = await readFile(new URL('../node_modules/axe-core/axe.min.js', import.meta.url), 'utf8');
      for (const [skin, width] of [['noche', 1180], ['grafito', 1180], ['calido', 1180], ['claro', 1180], ['noche', 480], ['claro', 480]] as const) {
        await open(`skin=${skin}`, width);
        await approve('slide-intro', 'slide-results', 'slide-explanation');
        await type(field('slide-results', 2), 'CTR: 4,2 % · Conversión por clic: 11 %');
        await type(field('slide-results', 4), 'Informe sintético: 1.000 impresiones, 42 clics y 5 conversiones. Fuente: CSV sintético, fila 2; periodo abril de 2026. No son resultados reales.');
        await click('Exportar lo aprobado');
        await fits(`${skin} ${width}`);
        await top();
        await settled();
        await run(`${axe}; window.axe = axe`);
        const wrong = await command('POST', '/execute/async', { script: `const done = arguments[0]; axe.run(document.querySelector('.presentation'), { runOnly: ['wcag2a', 'wcag2aa'] }).then((r) => done(r.violations.map((v) => v.id + ' ' + v.nodes.map((n) => n.target.join() + ' ' + n.failureSummary).join(' | '))))`, args: [] });
        assert.deepEqual(wrong, [], `${skin} ${width}`);
        await shoot(`tira-${skin}-${width}`);
        await show('[data-approval="slide-results"]');
        await shoot(`cambio-${skin}-${width}`);
      }
      await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
      await open();
      await approve('slide-intro');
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
