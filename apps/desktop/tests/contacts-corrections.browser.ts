// Corregir a mano una revisión de contactos (#916) con el componente real, sin daemon y con personas
// inventadas: dudas, datos, bajas, orden, deshacer, descartar y salir. Requiere Chromium y ChromeDriver.
// Con OMABOT_CONTACTS_CAPTURES=<carpeta> guarda capturas por piel y ancho.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { after, before, test } from 'node:test';
import { createServer } from './vite-server.ts';

const [TAB, ENTER, ESCAPE, SPACE] = [0xe004, 0xe007, 0xe00c, 0x20].map((code) => String.fromCharCode(code));
const missing = ['chromedriver', 'chromium'].find((bin) => spawnSync(bin, ['--version'], { stdio: 'ignore' }).status !== 0);
let skip: string | false = missing ? `Falta ${missing}` : false;
let vite: Awaited<ReturnType<typeof createServer>> | undefined;
let driver: ReturnType<typeof spawn> | undefined;
let base = '';
let page = '';

const CSV = `Correo,Nombre,Empresa,Baja,Permiso,Interés,Fecha,Etapa
ana@example.com,Ana Ríos,Estudio Sur,no,sí,medio,2026-01-02,Nuevo
leo@example.com,Leo Vidal,Norte,no,sí,bajo,2026-03-01,Contactado
leo@example.com,Leonardo Vidal,Norte,no,sí,,2026-05-01,
mar@example.com,Mar Soto,Este,sí,sí,alto,2026-05-01,
eva@example.com,Eva Luna,,no,,alto,2026-04-01,
eva.luna@example.com,Eva Luna,Taller Oeste,no,sí,medio,2026-02-20,Propuesta
iker@example.com,Iker Paz,Oeste,no,sí,,,
`;

before(async () => {
  if (skip) return;
  vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  try {
    await vite.listen();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
    skip = 'El entorno bloquea el puerto local';
    return;
  }
  page = `http://127.0.0.1:${(vite.httpServer!.address() as { port: number }).port}/tests/fixtures/contacts-review.html`;
  driver = spawn('chromedriver', ['--port=0', '--allowed-ips=127.0.0.1'], { stdio: ['ignore', 'pipe', 'ignore'] });
  for await (const line of createInterface({ input: driver.stdout! })) {
    const port = line.match(/started successfully on port (\d+)/)?.[1];
    if (port) { base = `http://127.0.0.1:${port}/session`; break; }
  }
});
after(async () => {
  driver?.kill();
  await vite?.close();
});

async function request(method: string, route: string, body?: unknown): Promise<any> {
  const response = await fetch(base + route, {
    method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  const { value } = await response.json() as { value: any };
  if (!response.ok) throw new Error(value?.message ?? `WebDriver devolvió ${response.status}`);
  return value;
}

async function open(width: number, query = '') {
  const { sessionId } = await request('POST', '', { capabilities: { alwaysMatch: { browserName: 'chrome', unhandledPromptBehavior: 'accept',
    'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--force-prefers-reduced-motion'] } } } });
  const post = (route: string, body: unknown) => request('POST', `/${sessionId}${route}`, body);
  const run = <T = any>(script: string): Promise<T> => post('/execute/sync', { script: `const $ = (s) => document.querySelector(s);
    const button = (label, inside = '#app') => [...document.querySelectorAll(inside + ' button')].find((b) => b.checkVisibility() && (b.ariaLabel || b.textContent.trim()) === label);
    const T = window.__contactsReviewTest; ${script}`, args: [] });
  const until = async (condition: string) => {
    const deadline = Date.now() + 15_000;
    while (!(await run(`return !!(${condition})`))) {
      if (Date.now() > deadline) throw new Error(`No llega: ${condition}`);
      await new Promise((resolve) => setTimeout(resolve, 40));
    }
  };
  await post('/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 900, deviceScaleFactor: 1, mobile: false } });
  await post('/url', { url: `${page}?${query}` });
  await until(`$('#contacts-review-heading') && document.activeElement === $('#contacts-review-heading')`);
  const app = {
    run, until,
    press: (...keys: string[]) => post('/actions', { actions: [{ type: 'key', id: 'teclado', actions: keys.flatMap((value) => [{ type: 'keyDown', value }, { type: 'keyUp', value }]) }] }),
    click: async (label: string, inside?: string) => {
      await until(`button(${JSON.stringify(label)}${inside ? `, '${inside}'` : ''})`);
      await run(`button(${JSON.stringify(label)}${inside ? `, '${inside}'` : ''}).click()`);
    },
    paste: (csv: string) => run(`const area = $('#contacts-csv'); area.value = ${JSON.stringify(csv)}; area.dispatchEvent(new Event('input', { bubbles: true }))`),
    review: async (csv: string) => {
      await app.paste(csv);
      await app.click('Revisar contactos');
      await until(`document.activeElement === $('#contacts-result-heading')`);
    },
    set: (selector: string, value: string) => run(`const field = $(${JSON.stringify(selector)}); field.value = ${JSON.stringify(value)}; field.dispatchEvent(new Event(field.matches('select, input:not([type=search])') ? 'change' : 'input', { bubbles: true }))`),
    row: (row: number) => run<string>(`return $('[data-row="${row}"]').closest('li').querySelector('.person').innerText.replace(/\\s+/g, ' ')`),
    /** La guardia pide medio segundo entre decisiones. */
    calm: () => new Promise((resolve) => setTimeout(resolve, 550)),
    fits: async () => assert.deepEqual(await run(`const view = $('#vista'); return [document.documentElement.scrollWidth <= innerWidth, view.scrollWidth <= view.clientWidth]`), [true, true], `cabe a ${width} px`),
    capture: async (name: string) => {
      const folder = process.env.OMABOT_CONTACTS_CAPTURES;
      if (!folder) return;
      await mkdir(folder, { recursive: true });
      await writeFile(path.join(folder, `${name}-${width}.png`), Buffer.from(await request('GET', `/${sessionId}/screenshot`), 'base64'));
    },
    close: () => request('DELETE', `/${sessionId}`),
  };
  return app;
}

test('corrige con teclado, deshace, exporta y no levanta una exclusión sin motivo', { timeout: 120_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open(480);
  t.after(app.close);
  await app.review(CSV);
  await app.fits();

  // Dudas: una cada vez. Mantener Intro o un segundo Intro seguido no decide la siguiente.
  assert.match(await app.run(`return $('.doubts').innerText`), /Duda 1 de 2[\s\S]*Fila 3\s+Fila 4[\s\S]*Leo Vidal\s+Leonardo Vidal/);
  await app.run(`button('Es la misma persona').focus()`);
  await app.press(ENTER, ENTER);
  await app.until(`/Fila 6/.test($('.doubts thead').textContent)`);
  assert.equal(await app.run(`return T.contactsSession('uno').corrections.size`), 1, 'el segundo Intro no ha decidido la otra');
  assert.match(await app.row(4), /Misma persona: filas 3 y 4/);
  await app.calm();
  await app.press(ENTER);
  await app.until(`document.activeElement === $('#contacts-doubts-heading') && /No quedan dudas/.test(document.activeElement.textContent)`);
  // Unir a Eva con la fila de permiso desconocido la deja fuera.
  assert.match(await app.row(7), /No se sabe si hay permiso en la fila 6.*Excluida/);

  // Aclarar: sin respuesta o sin motivo no vale.
  await app.run(`$('[data-row="7"]').focus()`);
  await app.press(ENTER);
  await app.until(`document.activeElement.id === 'contact-7-name'`);
  await app.fits();
  await app.calm();
  await app.click('Guardar la aclaración');
  await app.until(`/Elige una respuesta/.test($('.clear [role=alert]').textContent) && document.activeElement.type === 'radio'`);
  await app.press(SPACE);
  await app.calm();
  await app.click('Guardar la aclaración');
  await app.until(`/Escribe cómo lo sabes/.test($('.clear [role=alert]').textContent) && document.activeElement.matches('textarea')`);
  assert.match(await app.row(7), /Excluida/);
  await app.press(...'Me lo dijo en la feria');
  await app.calm();
  await app.click('Guardar la aclaración');
  await app.until(`document.activeElement.matches('.verdict') && /Se le puede escribir\\. Lo has aclarado tú: Me lo dijo en la feria/.test(document.activeElement.textContent)`);

  // Un dato se corrige al salir del campo y dice cómo estaba; Escape cierra y devuelve el foco.
  await app.run(`$('#contact-7-next').focus()`);
  await app.press(...'=Llamar', TAB);
  await app.until(`/Corregido\\. Antes: vacío/.test($('.editor').textContent)`);
  await app.press(ESCAPE);
  await app.until(`!$('.editor') && document.activeElement.dataset.row === '7'`);

  // Una baja se marca de una vez, y se deshace.
  await app.click('Corregir la fila 2');
  await app.click('Marcar como baja');
  await app.until(`/Lo has marcado tú como baja/.test($('.verdict').textContent)`);
  await app.click('Listo');
  await app.click('Deshacer lo último');
  await app.until(`/Apto, puesto/.test($('[data-row="2"]').closest('li').textContent)`);

  // Orden propuesto: por puesto, con las flechas de cada contacto; el foco va con la fila.
  await app.set('#contacts-sort', 'position');
  const order = () => app.run(`return [...document.querySelectorAll('.people [data-row]')].map((b) => b.dataset.row)`);
  assert.deepEqual((await order()).slice(0, 3), ['6', '7', '2']);
  await app.run(`button('Subir la fila 2').focus()`);
  await app.press(ENTER);
  await app.until(`document.querySelector('.people [data-row]').dataset.row === '2' && document.activeElement.ariaLabel === 'Subir la fila 2'`);

  // Lo corregido sigue al filtrar, al ordenar y al volver a analizar el mismo archivo.
  await app.set('#contacts-filter', 'corrected');
  await app.set('#contacts-sort', 'name');
  assert.deepEqual((await order()).sort(), ['2', '3', '4', '6', '7']);
  await app.review(CSV);
  assert.match(await app.run(`return $('.contacts .status').textContent`), /Tus 5 correcciones siguen puestas/);
  assert.match(await app.row(2), /Corregida por ti.*Apto, puesto 1/);

  // La exportación de aptos no basta para darlo por guardado: no dice nada de los excluidos.
  await app.click('Exportar solo los aptos (4)');
  await app.until(`T.downloads.length === 1`);
  assert.deepEqual(await app.run(`return T.pendingContacts()`), ['uno']);
  await app.click('Exportar la revisión completa');
  await app.until(`T.downloads.length === 2`);
  assert.deepEqual(await app.run(`return T.pendingContacts()`), []);
  const [eligible, review] = await app.run(`return T.downloads`);
  assert.match(eligible.text, /^ana@example\.com,.*Puesto elegido: 1/m);
  assert.match(eligible.text, /^eva@example\.com,.*,'=Llamar,c[0-9a-f]{16},6 7,.*Motivo: Me lo dijo en la feria/m);
  assert.ok(!eligible.text.includes('mar@example.com'));
  assert.equal(review.name, 'contactos-revision.csv');
  assert.match(review.text, /^mar@example\.com,.*no,,Consta una baja,5,/m);

  assert.equal(await app.run(`return localStorage.length + sessionStorage.length`), 0, 'nada queda en el navegador');
  assert.equal(await app.run(`return T.sent.length`), 0, 'nada va al chat');
  await app.fits();
});

test('una baja declarada para dos filas sigue en las dos al separarlas, y se deshace donde se ve', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open(480);
  t.after(app.close);
  await app.review('Correo,Nombre,Baja,Permiso\neva@example.com,Eva,,\neva.luna@example.com,Eva,no,sí\n');
  await app.click('Es la misma persona');
  await app.click('Corregir la fila 3');
  await app.run(`$('[name$=unsubscribe][value=yes]').click(); const field = $('.clear textarea'); field.value = 'Lo pidió por carta'; field.dispatchEvent(new Event('input', { bubbles: true }))`);
  await app.calm();
  await app.click('Guardar la aclaración');
  await app.until(`/Has indicado que es baja: Lo pidió por carta/.test($('.verdict').textContent)`);
  assert.equal(await app.run(`return !!$('.clear')`), false, 'para decir otra cosa, antes se deshace');
  await app.click('Listo');
  await app.run(`$('.log').open = true`);
  await app.click('Deshacer: Filas 2 y 3: son la misma persona');
  await app.until(`T.contactsSession('uno').corrections.size === 1`);
  assert.match(await app.row(3), /Has indicado que es baja.*Excluida/);
  await app.click('Corregir la fila 3');
  assert.match(await app.run(`return $('.editor').textContent`), /Filas 2 y 3\. Aclarado: baja, sí \(el archivo decía «no», y nada en alguna fila\)/);
  await app.click('Deshacer la aclaración');
  await app.until(`/Se le puede escribir/.test($('.verdict').textContent)`);
});

test('avisa antes de perder lo corregido, no mezcla canales y descarta todo', { timeout: 120_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open(1280);
  t.after(app.close);
  await app.review(CSV);
  await app.click('Son distintas');
  await app.until(`T.pendingContacts().length === 1`);
  assert.equal(await app.run(`const event = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(event); return event.defaultPrevented`), true, 'cerrar la página avisa');

  // Otro canal empieza vacío; al volver, todo sigue.
  await app.run(`T.go('dos')`);
  await app.until(`!$('.result') && $('#contacts-csv').value === ''`);
  await app.run(`T.go('uno')`);
  await app.until(`/Sigues donde lo dejaste, con 1 corrección/.test($('.status').textContent) && $('.result')`);
  assert.match(await app.row(4), /Persona distinta/);

  // Otro archivo: se pregunta antes de revisarlo, y se puede volver al anterior.
  const other = 'Correo,Nombre,Baja,Permiso\nnoa@example.com,Noa,no,sí\n';
  await app.paste(other);
  await app.until(`/no es el de tus correcciones/.test($('.other')?.textContent) && !$('.result')`);
  const before = await app.run(`return T.requests.length`);
  await app.click('Revisar contactos');
  await app.until(`$('.confirm').open && document.activeElement.textContent.trim() === 'No, conservarlas'`);
  await app.press(ENTER);
  await app.until(`!$('.confirm').open`);
  assert.equal(await app.run(`return T.requests.length`), before);
  await app.click('Volver al anterior');
  await app.until(`$('.result') && T.contactsSession('uno').corrections.size === 1`);

  // Cerrar avisa; Escape conserva.
  await app.click('Cerrar revisión de contactos');
  await app.until(`$('.confirm').open && /1 corrección no está/.test($('.confirm').textContent)`);
  await app.press(ESCAPE);
  await app.until(`!$('.confirm').open && $('.result')`);

  await app.click('Descartar la importación');
  await app.until(`$('.confirm').open && /1 corrección tuya/.test($('.confirm').textContent)`);
  await app.calm();
  await app.click('Descartar todo', '.confirm');
  await app.until(`document.activeElement === $('#contacts-review-heading') && !$('.result')`);
  assert.equal(await app.run(`return $('#contacts-csv').value + (T.contactsSession('uno') ? 'queda' : '')`), '');
  assert.equal(await app.run(`const event = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(event); return event.defaultPrevented`), false);
  await app.click('Cerrar revisión de contactos');
  await app.until(`$('#contacts-closed')`);
});

test('5.000 filas: la lista va por páginas y corregir responde enseguida', { timeout: 120_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open(1280);
  t.after(app.close);
  const csv = await app.run<string>(`return T.bigCsv(5000)`);
  // El límite del daemon son 256 KiB: se acorta lo que sobra para que quepan.
  await app.review(csv.replaceAll('@example.com', '@x.test').replaceAll(',2026-', ',2026-'));
  await app.until(`document.querySelectorAll('.people > li').length === 50`);
  assert.match(await app.run(`return $('.pager').textContent`), /1–50 de 5000/);
  const spent = await app.run<number>(`const start = performance.now(); button('Son distintas').click(); $('.people').offsetHeight; return performance.now() - start`);
  await app.click('Corregir la fila 4');
  const marked = await app.run<number>(`const start = performance.now(); button('Marcar como baja').click(); await 0; $('.people').offsetHeight; return performance.now() - start`.replace('await 0; ', ''));
  t.diagnostic(`decidir: ${Math.round(spent)} ms; marcar una baja: ${Math.round(marked)} ms`);
  // Holgura para una máquina cargada: lo que se nota empieza en torno a 100 ms.
  assert.ok(spent < 1000 && marked < 1000, `${spent} y ${marked} ms`);
  await app.click('Listo');
  await app.set('#contacts-search', 'p4321@');
  await app.until(`document.querySelectorAll('.people > li').length === 1`);
});

test('accesible y sin desbordar en las tres pieles y el tema claro', { timeout: 180_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const axe = readFileSync(new URL('../node_modules/axe-core/axe.min.js', import.meta.url), 'utf8');
  for (const [skin, width] of [['noche', 1280], ['noche', 480], ['grafito', 1280], ['calido', 1280], ['calido', 480], ['omarchy', 1280], ['omarchy', 480]] as const) {
    const app = await open(width, `piel=${skin}`);
    try {
      await app.review(CSV);
      await app.run(`$('.totals').scrollIntoView()`);
      await app.capture(`dudas-${skin}`);
      await app.click('Es la misma persona');
      await app.click('Corregir la fila 6');
      await app.set('#contact-6-stage', 'Propuesta enviada');
      await app.calm();
      await app.click('Guardar la aclaración');
      await app.fits();
      await app.run(`${axe}; window.__axe = null; axe.run('#app', { runOnly: ['wcag2a', 'wcag2aa'] }).then((r) => { window.__axe = r.violations.map((v) => v.id + ': ' + v.nodes.map((n) => n.target + ' ' + n.failureSummary).join(' | ')); })`);
      await app.until(`window.__axe`);
      assert.deepEqual(await app.run(`return window.__axe`), [], `${skin} a ${width} px`);
      await app.run(`$('[data-row="6"]').closest('li').scrollIntoView()`);
      await app.capture(`corregir-${skin}`);
      await app.click('Listo');
      await app.run(`$('.log').open = true; $('.list-head').scrollIntoView()`);
      await app.capture(`lista-${skin}`);
      await app.click('Descartar la importación');
      await app.capture(`descartar-${skin}`);
    } finally {
      await app.close();
    }
  }
});
