// Marco de la app (#545) con la App real y un equipo ficticio (`fixtures/app-frame.html`): la selección
// acompaña a quien está elegido, lo que se cierra desaparece ya y devuelve el foco, los contadores y
// el plan se leen, y con movimiento reducido no se mueve nada. Requiere Chromium y ChromeDriver.
// Con OMABOT_FRAME_CAPTURES=<carpeta> guarda una captura por piel y ancho.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { after, before, test } from 'node:test';
import { createServer } from './vite-server.ts';

const CTRL = '', ESCAPE = '', DOWN = '', RIGHT = '';
const missing = ['chromedriver', 'chromium'].find((bin) => spawnSync(bin, ['--version'], { stdio: 'ignore' }).status !== 0);
let skip: string | false = missing ? `Falta ${missing}` : false;
let vite: Awaited<ReturnType<typeof createServer>> | undefined;
let driver: ReturnType<typeof spawn> | undefined;
let base = '';
let page = '';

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
  page = `http://127.0.0.1:${(vite.httpServer!.address() as { port: number }).port}/tests/fixtures/app-frame.html`;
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

async function open(query: string, width: number, args: string[] = []) {
  const { sessionId } = await request('POST', '', { capabilities: { alwaysMatch: { browserName: 'chrome',
    'goog:chromeOptions': {
      prefs: { 'intl.accept_languages': 'es-ES,es' },
      args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', ...args],
    } } } });
  const post = (route: string, body: unknown) => request('POST', `/${sessionId}${route}`, body);
  const run = <T = any>(script: string): Promise<T> => post('/execute/sync', { script, args: [] });
  const until = async (condition: string) => {
    const deadline = Date.now() + 15_000;
    while (!(await run(`return !!(${condition})`))) {
      if (Date.now() > deadline) throw new Error(`No llega: ${condition}`);
      await new Promise((resolve) => setTimeout(resolve, 40));
    }
  };
  await post('/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 860, deviceScaleFactor: 1, mobile: false } });
  await post('/url', { url: `${page}?${query}` });
  await until(`document.querySelector('.column .item.current') && document.querySelector('#msg:enabled') && __frame.store.attention`);
  return {
    run, until,
    press: (...keys: string[]) => post('/actions', { actions: [{ type: 'key', id: 'teclado', actions: [
      ...keys.map((value) => ({ type: 'keyDown', value })), ...[...keys].reverse().map((value) => ({ type: 'keyUp', value })),
    ] }] }),
    capture: async (name: string) => {
      const folder = process.env.OMABOT_FRAME_CAPTURES;
      if (!folder) return;
      await mkdir(folder, { recursive: true });
      await writeFile(path.join(folder, `${name}-${width}.png`), Buffer.from(await request('GET', `/${sessionId}/screenshot`), 'base64'));
    },
    close: () => request('DELETE', `/${sessionId}`),
  };
}

/** ¿La marca de selección de `list` cubre exactamente a su elegido? */
const covers = (list: string, chosen: string) => `(() => {
  const mark = document.querySelector('${list} > .glide')?.getBoundingClientRect();
  const item = document.querySelector('${list} ${chosen}')?.getBoundingClientRect();
  return mark && item && ['left', 'top', 'width', 'height'].every((k) => Math.abs(mark[k] - item[k]) < 1);
})()`;

test('la selección, la paleta y el panel acompañan y sueltan el foco', { timeout: 90_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche', 1440);
  t.after(app.close);
  const rail = covers('.rail', '[aria-current]');
  const column = covers('.column', '.item[aria-current]');
  await app.until(`${rail} && ${column}`);

  // Cambiar de conversación y de pantalla: la marca llega al nuevo elegido.
  await app.press(CTRL, '4');
  await app.until(`document.querySelector('.item.current .name')?.textContent === 'Programador' && ${column}`);
  await app.run(`document.querySelector('.rail-item[aria-label^="Tareas"]').click()`);
  await app.until(`document.querySelector('.rail-item[aria-current]')?.ariaLabel.startsWith('Tareas') && ${rail}`);
  await app.until(`!document.querySelector('.column').classList.contains('gliding')`);
  await app.press(CTRL, '1');
  await app.until(`document.querySelector('#msg:enabled') && ${column}`);

  // El plan se cuenta en tramos y en texto; un contador cambia sin perder su nombre accesible.
  await app.run(`__frame.plan('coordi', 2)`);
  await app.until(`document.querySelectorAll('.front .step.done').length === 2`);
  assert.equal(await app.run(`return document.querySelectorAll('.front .step').length`), 5);
  assert.match(await app.run(`return document.querySelector('.front .meta').textContent`), /^2\/5 pasos · /);
  await app.run(`return __frame.attention(12)`);
  await app.until(`document.querySelector('[aria-label="Te necesita: 12 pendientes"] .rail-count')?.textContent === '12'`);

  // Paleta: la marca sigue a las flechas; al cerrar no queda diálogo ni campo y el foco vuelve ya.
  await app.run(`document.getElementById('msg').focus()`);
  await app.press(CTRL, 'k');
  const list = covers('.list', '[aria-selected="true"]');
  await app.until(`document.activeElement.matches('[role=combobox]') && ${list}`);
  await app.press(DOWN);
  await app.until(`document.querySelector('#pal-1[aria-selected=true]') && ${list}`);
  await app.press(ESCAPE);
  assert.deepEqual(await app.run(`return [document.querySelectorAll('[role=dialog], [role=combobox]').length, document.activeElement.id]`), [0, 'msg']);
  await app.until(`!document.querySelector('.farewell')`);

  // Panel: las pestañas mueven la marca y plegarlo devuelve el foco al botón que lo abrió.
  await app.run(`document.getElementById('right-panel-toggle').click()`);
  const tabs = covers('[role=tablist]', '[aria-selected="true"]');
  await app.until(`document.activeElement.id === 'right-tab-bot' && ${tabs}`);
  await app.press(RIGHT);
  await app.until(`document.activeElement.id === 'right-tab-attention' && ${tabs}`);
  await app.run(`document.querySelector('#right-panel .close').click()`);
  await app.until(`!document.getElementById('right-panel') && document.activeElement.id === 'right-panel-toggle'`);
  await app.until(`!document.querySelector('.farewell')`);
});

test('«Pedirle ideas» deja la petición escrita sin enviarla ni pisar un borrador', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  for (const width of [1440, 480]) {
    const app = await open('piel=calido&equipo=vacio', width);
    try {
      const ask = `[...document.querySelectorAll('#right-bot button')].find((b) => b.textContent === 'Pedirle ideas')`;
      await app.run(`document.getElementById('right-panel-toggle').click()`);
      await app.until(ask);
      await app.run(`${ask}.click()`);
      await app.until(`document.activeElement.id === 'msg' && document.activeElement.value.startsWith('¿Qué mejorarías')`);
      assert.equal(await app.run(`return document.querySelectorAll('.user').length`), 0, 'no se envía nada');
      await app.run(`const box = document.getElementById('msg'); box.value = 'Mi borrador'; box.dispatchEvent(new Event('input', { bubbles: true }))`);
      await app.run(`if (!document.getElementById('right-panel')) document.getElementById('right-panel-toggle').click()`);
      await app.until(ask);
      await app.run(`${ask}.click()`);
      await app.until(`document.activeElement.id === 'msg'`);
      assert.equal(await app.run(`return document.getElementById('msg').value`), 'Mi borrador');
    } finally {
      await app.close();
    }
  }
});

test('Páginas: las herramientas van en un menú y al cerrarlas se vuelve donde se estaba', { timeout: 120_000 }, async (t) => {
  if (skip) return t.skip(skip);
  for (const width of [1440, 480]) {
    const app = await open('piel=noche', width);
    try {
      const button = (label: string) => `[...document.querySelectorAll('.pages button')].find((b) => b.checkVisibility() && b.textContent.trim() === '${label}')`;
      const fits = async (what: string) => assert.deepEqual(await app.run(`const pages = document.querySelector('.pages');
        return [document.documentElement.scrollWidth <= innerWidth, pages.scrollWidth <= pages.clientWidth]`), [true, true], `${what} a ${width} px`);
      await app.run(`__frame.store.pagesChannel = __frame.store.channel.id`);
      await app.until(`document.querySelector('.page-list button')`);
      await app.run(`document.querySelector('.page-list button').click()`);
      await app.until(button('Revisar'));
      for (const [label, heading, close] of [
        ['Evaluar informes de búsqueda', 'search-report-heading', 'Cerrar'],
        ['Revisar contactos CSV', 'contacts-review-heading', 'Cerrar revisión de contactos'],
        ['Probar borrador de presentación', 'presentation-heading', 'Cerrar'],
        ['Revisar campaña multicanal', 'campaign-heading', 'Cerrar'],
      ]) {
        assert.equal(await app.run(`return !!${button(label)}`), false, 'el menú está cerrado');
        await app.run(`${button('Herramientas')}.click()`);
        await app.until(button(label));
        await fits('el menú cabe');
        await app.run(`${button(label)}.click()`);
        await app.until(`document.activeElement.id === '${heading}'`);
        assert.equal(await app.run(`return !!document.querySelector('.pages article .markdown')`), false, 'ocupa el sitio de la página');
        await fits(label);
        await app.run(`${button(close)}.click()`);
        await app.until(`document.activeElement.textContent.trim() === 'Herramientas' && document.querySelector('.pages article .markdown')`);
      }
      await app.run(`${button('Herramientas')}.click()`);
      await app.until(button('Revisar contactos CSV'));
      await app.press(ESCAPE);
      await app.until(`!${button('Revisar contactos CSV')} && document.activeElement.textContent.trim() === 'Herramientas'`);
      await app.run(`${button('Revisar')}.click()`);
      await app.until(`document.querySelector('#document-draft-text')`);
      assert.equal(await app.run(`return !!${button('Herramientas')}`), false, 'al revisar un documento no se ofrecen');
      await fits('el editor');
    } finally {
      await app.close();
    }
  }
});

test('un borrador que no cupo se avisa fuera del editor, se puede abrir y frena el cierre', { timeout: 120_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const closing = `const e = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(e); return e.defaultPrevented`;
  const notice = `document.querySelector('.unsaved')`;
  for (const width of [1440, 480]) {
    const app = await open('piel=noche', width);
    try {
      const click = async (scope: string, label: string) => {
        const button = `[...document.querySelectorAll('${scope} button')].find((b) => b.checkVisibility() && !b.disabled && b.textContent.trim() === '${label}')`;
        await app.until(button);
        await app.run(`${button}.click()`);
      };
      const write = (text: string) => app.run(`const e = document.querySelector('#document-draft-text'); e.value = ${JSON.stringify(text)}; e.dispatchEvent(new Event('input'))`);
      const full = (on: boolean) => app.run(`const put = window.__put ??= Storage.prototype.setItem;
        Storage.prototype.setItem = ${on} ? () => { throw new DOMException('lleno', 'QuotaExceededError'); } : put`);
      assert.equal(await app.run(closing), false, 'sin nada pendiente se cierra sin preguntar');
      assert.equal(await app.run(`return !!${notice}`), false);
      await app.run('__frame.store.pagesChannel = __frame.store.channel.id');
      await app.until(`document.querySelector('.page-list button')`);
      await app.run(`document.querySelector('.page-list button').click()`);
      await click('.pages', 'Revisar');
      await app.until(`document.querySelector('#document-draft-text')`);
      await full(true);
      await write('Lo que no cabe.');
      await app.until(`document.body.textContent.includes('Este borrador no se está guardando')`);
      assert.equal(await app.run(`return !!${notice}`), false, 'con el editor delante ya lo dice él');
      // Cambiar de canal quita el editor de en medio.
      await app.run(`void __frame.store.open('boletín')`);
      await app.until(`${notice}?.textContent.includes('Hay un borrador sin guardar')`);
      assert.equal(await app.run(`return document.documentElement.scrollWidth <= innerWidth && ${notice}.getBoundingClientRect().right <= innerWidth`), true);
      assert.match(await app.run(`return ${notice}.textContent`), /No cabe en este equipo/);
      // Se puede recuperar sin abrirlo, aunque su página ya no se lea; sin portapapeles, se enseña.
      await app.run(`Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { if (window.__noClipboard) throw new Error('no'); window.__copied = text; } } })`);
      await click('.unsaved', 'Copiar el texto');
      await app.until(`${notice}.textContent.includes('Texto copiado.')`);
      assert.equal(await app.run('return window.__copied'), 'Lo que no cabe.');
      await app.run('window.__noClipboard = true');
      await click('.unsaved', 'Copiar el texto');
      await app.until(`document.querySelector('.unsaved textarea')?.value === 'Lo que no cabe.'`);
      await app.run('window.__noClipboard = false');
      assert.equal(await app.run(closing), true, 'cerrar pregunta aunque no haya ningún editor abierto');
      await app.capture('borrador-sin-guardar');
      await click('.unsaved', 'Abrir el borrador');
      await app.until(`document.querySelector('#document-draft-text')?.value === 'Lo que no cabe.'`);
      await app.until(`!${notice}`);
      // «Cerrar igualmente» lo deja otra vez en memoria; con sitio, se guarda al volver a la ventana.
      await click('.pages', 'Cerrar revisión');
      await click('.pages', 'Cerrar igualmente');
      await app.until(notice);
      await app.run(`__frame.store.view = { kind: 'tasks' }`);
      await app.until(`!document.querySelector('.pages')`);
      assert.equal(await app.run(`return !!${notice}`), true, 'se ve en cualquier pantalla');
      await full(false);
      await app.run(`window.dispatchEvent(new Event('focus'))`);
      await app.until(`!${notice}`);
      assert.equal(await app.run(closing), false);
      assert.ok(await app.run(`return Object.values(localStorage).some((v) => v.includes('Lo que no cabe.'))`), 'ya está guardado');
      // Si la causa es otra ventana, no se dice que no cabe.
      await app.run(`void __frame.store.openDraft('canal-general', 'p-doc')`);
      await app.until(`document.querySelector('#document-draft-text')?.value === 'Lo que no cabe.'`);
      await app.run(`for (const k of Object.keys(localStorage)) if (k.endsWith(':marca')) localStorage.setItem(k, '99-otra~')`);
      await write('Aquí digo otra cosa.');
      await app.until(`document.body.textContent.includes('ha cambiado en otra ventana')`);
      await app.run(`void __frame.store.open('boletín')`);
      await app.until(`${notice}?.textContent.includes('También se ha cambiado en otra ventana')`);
      assert.doesNotMatch(await app.run(`return ${notice}.textContent`), /No cabe/);
      await click('.unsaved', 'Abrir el borrador');
      await click('.pages', 'Quedarme con este');
      await app.until(`!${notice}`);
      // La presentación también se abre desde el aviso.
      await app.run(`void __frame.store.openDraft('canal-general')`);
      await app.until(`document.querySelector('.presentation input')`);
      await full(true);
      await app.run(`const i = document.querySelector('.presentation input'); i.value = 'Otro título'; i.dispatchEvent(new Event('input', { bubbles: true })); i.dispatchEvent(new Event('change', { bubbles: true }))`);
      await app.run(`void __frame.store.open('boletín')`);
      await click('.unsaved', 'Abrir el borrador');
      await app.until(`document.querySelector('.presentation input')?.value === 'Otro título'`);
      await full(false);
    } finally {
      await app.close();
    }
  }
});

test('cerrar la ventana con un borrador que no cabe pregunta dentro de la app', { timeout: 120_000 }, async (t) => {
  if (skip) return t.skip(skip);
  for (const width of [1000, 480]) {
    const app = await open('piel=noche&escritorio', width);
    try {
      const write = (text: string) => app.run(`const e = document.querySelector('#document-draft-text'); e.value = ${JSON.stringify(text)}; e.dispatchEvent(new Event('input'))`);
      const full = (on: boolean) => app.run(`const put = window.__put ??= Storage.prototype.setItem;
        Storage.prototype.setItem = ${on} ? () => { throw new DOMException('lleno', 'QuotaExceededError'); } : put`);
      const press = async (label: string) => app.run(`[...document.querySelectorAll('dialog.closing button')].find((b) => b.textContent.trim() === '${label}').click()`);
      const closed = () => app.run<number>('return __frame.destroyed()');
      const asking = `document.querySelector('dialog.closing').open`;
      const settle = () => new Promise((resolve) => setTimeout(resolve, 150));
      // Sin nada pendiente nadie escucha: con la API simulada, nada contesta y cerraría el sistema.
      await app.run('void __frame.closeWindow()');
      await settle();
      assert.deepEqual([await closed(), await app.run(`return ${asking}`)], [0, false]);
      await app.run(`void __frame.store.openDraft('canal-general', 'p-doc')`);
      await app.until(`document.querySelector('#document-draft-text')`);
      await full(true);
      await write('Lo que no cabe.');
      await app.until(`document.body.textContent.includes('Este borrador no se está guardando')`);
      await settle();
      await app.run('void __frame.closeWindow()');
      await app.until(asking);
      assert.equal(await closed(), 0);
      assert.match(await app.run(`return document.querySelector('dialog.closing').innerText`), /Hay un borrador sin guardar/);
      assert.equal(await app.run(`const r = document.querySelector('dialog.closing').getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight`), true);
      assert.equal(await app.run('return document.activeElement.textContent.trim()'), 'Volver al borrador', 'Intro no cierra ni pierde nada');
      await app.capture('cerrar-con-borrador');
      await app.run(`Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { window.__copied = text; } } })`);
      await press('Copiar el texto');
      await app.until(`document.querySelector('dialog.closing').innerText.includes('Texto copiado.')`);
      assert.equal(await app.run('return window.__copied'), 'Lo que no cabe.');
      await press('Volver al borrador');
      await app.until(`!${asking}`);
      // También cuando su editor ya no está: «Volver» lo abre.
      await app.run(`void __frame.store.open('boletín')`);
      await app.until(`document.querySelector('.unsaved')`);
      await app.run('void __frame.closeWindow()');
      await app.until(asking);
      await press('Volver al borrador');
      await app.until(`document.querySelector('#document-draft-text')?.value === 'Lo que no cabe.'`);
      await app.run('void __frame.closeWindow()');
      await app.until(asking);
      await press('Cerrar igualmente');
      await app.until('__frame.destroyed() === 1');
    } finally {
      await app.close();
    }
  }
  // Con sitio otra vez, el último intento lo guarda y se cierra sin preguntar.
  const app = await open('piel=noche&escritorio', 1000);
  try {
    await app.run(`void __frame.store.openDraft('canal-general', 'p-doc')`);
    await app.until(`document.querySelector('#document-draft-text')`);
    await app.run(`window.__put = Storage.prototype.setItem; Storage.prototype.setItem = () => { throw new DOMException('lleno', 'QuotaExceededError'); };
      const e = document.querySelector('#document-draft-text'); e.value = 'Ahora sí cabe.'; e.dispatchEvent(new Event('input'))`);
    await app.until(`document.body.textContent.includes('Este borrador no se está guardando')`);
    await new Promise((resolve) => setTimeout(resolve, 150));
    await app.run('Storage.prototype.setItem = window.__put; void __frame.closeWindow()');
    await app.until('__frame.destroyed() === 1');
    assert.equal(await app.run(`return document.querySelector('dialog.closing').open`), false);
    assert.ok(await app.run(`return Object.values(localStorage).some((v) => v.includes('Ahora sí cabe.'))`));
  } finally {
    await app.close();
  }
});

test('con movimiento reducido no hay animaciones del marco', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche', 1440, ['--force-prefers-reduced-motion']);
  t.after(app.close);
  assert.equal(await app.run(`return matchMedia('(prefers-reduced-motion: reduce)').matches`), true);
  const moving = `document.getAnimations().filter((a) => a.playState === 'running' && !a.effect.target.closest('.mascot, svg')).length`;
  await app.press(CTRL, 'k');
  await app.until(`document.querySelector('[role=combobox]')`);
  assert.equal(await app.run(`return ${moving}`), 0);
  await app.press(ESCAPE);
  assert.equal(await app.run(`return document.querySelectorAll('.farewell').length + ${moving}`), 0, 'cerrar no deja copia');
  await app.press(CTRL, '3');
  await app.until(covers('.column', '.item[aria-current]'));
  assert.equal(await app.run(`return ${moving}`), 0);
});

test('nada se desborda en ninguna piel, tampoco a 480 px', { timeout: 120_000 }, async (t) => {
  if (skip) return t.skip(skip);
  for (const skin of ['noche', 'grafito', 'calido', 'omarchy']) {
    for (const width of [1440, 480]) {
      const app = await open(`piel=${skin}`, width);
      try {
        await app.run(`__frame.plan('coordi', 2); if (innerWidth < 720) document.querySelector('.nav-toggle').click()`);
        await app.until(`document.querySelector('.front .step.done')`);
        const wide = await app.run<string[]>(`
          const out = [...document.querySelectorAll('.navigation button, .rail, .column, .foot')]
            .filter((el) => { const r = el.getBoundingClientRect(); return el.checkVisibility() && (r.right > innerWidth + 1 || r.left < -1 && !document.getAnimations().length); });
          return out.map((el) => el.className).concat(document.documentElement.scrollWidth > innerWidth ? ['página'] : []);`);
        assert.deepEqual(wide, [], `${skin} a ${width} px`);
        await app.capture(skin);
      } finally {
        await app.close();
      }
    }
  }
});

test('una revisión de contactos a medias se retoma desde Páginas del canal', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche&escritorio', 480);
  t.after(app.close);
  await app.run(`__frame.store.pagesChannel = __frame.store.channel.id;
    return import('/src/lib/contacts-session.ts').then(({ keepContacts }) => keepContacts(__frame.store.channel.id, {
      csv: 'Correo,Baja,Permiso\\nana@example.com,no,\\n', source: 'lista.csv', exported: new Map(),
      corrections: new Map([['unsubscribe:2', { kind: 'unsubscribe', rows: [2] }]]),
      review: { rows: [{ row: 2, class: 'unique', class_label: 'Única o primera aparición', eligible: false, exclusion_cause: 'permission_unknown', reason: '', position: null }],
        missing_columns: [], unique_contacts: 1, exact_duplicates: 0, uncertain_rows: 0, excluded_rows: 1, eligible_contacts: 0, ranking: '',
        possible_matches: [], possible_matches_truncated: false, eligible_csv: '' },
    }))`);
  await app.until(`document.querySelector('.halfway')?.textContent.includes('con 1 corrección')`);
  assert.equal(await app.run(`const pages = document.querySelector('.pages'); return pages.scrollWidth <= pages.clientWidth`), true);
  await app.run(`document.querySelector('.halfway button').click()`);
  await app.until(`document.activeElement.id === 'contacts-review-heading' && /Lo has marcado tú como baja/.test(document.querySelector('.people')?.textContent)`);
  assert.equal(await app.run(`return !!document.querySelector('.halfway')`), false);

  // Cerrar la ventana pregunta, también desde otra conversación, y «Volver» la abre.
  await app.run(`void __frame.store.open('boletín')`);
  await app.until(`!document.querySelector('.people') && document.querySelector('#msg:enabled')`);
  await app.run('void __frame.closeWindow()');
  await app.until(`document.querySelector('dialog.closing').open`);
  assert.equal(await app.run('return __frame.destroyed()'), 0);
  assert.match(await app.run(`return document.querySelector('dialog.closing').innerText`), /Hay una revisión de contactos sin exportar[^]*si cierras ahora, se pierden/);
  assert.equal(await app.run('return document.activeElement.textContent.trim()'), 'Volver a la revisión');
  await app.run('document.activeElement.click()');
  await app.until(`!document.querySelector('dialog.closing').open && document.querySelector('.people')`);
  await app.run('void __frame.closeWindow()');
  await app.until(`document.querySelector('dialog.closing').open`);
  await app.run(`[...document.querySelectorAll('dialog.closing button')].find((b) => b.textContent.trim() === 'Cerrar igualmente').click()`);
  await app.until('__frame.destroyed() === 1');
});

test('si se quita un chat con correcciones de contactos, se exportan o se descartan desde el aviso', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche&escritorio', 480);
  t.after(app.close);
  const keep = (channel: string) => app.run(`return import('/src/lib/contacts-session.ts').then(({ keepContacts }) => keepContacts('${channel}', {
    csv: 'Correo,Baja,Permiso\\nana@example.com,no,\\n', source: 'lista.csv', exported: new Map(),
    corrections: new Map([['unsubscribe:2', { kind: 'unsubscribe', rows: [2] }]]),
    review: { rows: [{ row: 2, class: 'unique', class_label: 'Única o primera aparición', eligible: false, exclusion_cause: 'permission_unknown', reason: '', position: null }],
      missing_columns: [], unique_contacts: 1, exact_duplicates: 0, uncertain_rows: 0, excluded_rows: 1, eligible_contacts: 0, ranking: '',
      possible_matches: [], possible_matches_truncated: false, eligible_csv: '' },
  }))`);
  const archive = (id: string) => app.run(`__frame.store.apply({ type: 'channel_updated', channel: { id: '${id}', name: 'quitado', created_at_ms: 1, members: [], archived: true } })`);
  const press = (label: string) => app.run(`[...document.querySelectorAll('.contacts-left button')].find((b) => b.textContent.trim() === '${label}').click()`);
  const left = () => app.run<string[]>(`return import('/src/lib/contacts-session.ts').then(({ contactsLeft }) => contactsLeft())`);
  const calm = () => new Promise((resolve) => setTimeout(resolve, 550));
  await app.run(`window.__saved = []; HTMLAnchorElement.prototype.click = function () { window.__saved.push(this.download); }`);
  await keep('canal-boletin');
  assert.equal(await app.run(`return !!document.querySelector('.contacts-left')`), false, 'con el chat en su sitio no hay aviso');
  await archive('canal-boletin');
  await app.until(`/El chat ya no está[^]*lista\\.csv, con 1 corrección sin exportar/.test(document.querySelector('.contacts-left')?.textContent)`);
  assert.equal(await app.run(`return document.documentElement.scrollWidth <= innerWidth`), true);
  await app.capture('contactos-sin-chat');

  // El aviso de cierre no promete llevar a un chat que no está: deja en el botón de exportar.
  await app.run('void __frame.closeWindow()');
  await app.until(`document.querySelector('dialog.closing').open`);
  assert.equal(await app.run('return document.activeElement.textContent.trim()'), 'Volver para exportarla');
  await app.run('document.activeElement.click()');
  await app.until(`!document.querySelector('dialog.closing').open && document.activeElement.textContent.trim() === 'Exportar la revisión completa'`);
  await press('Exportar la revisión completa');
  await app.until(`/Descarga preparada: lista-revision\\.csv/.test(document.querySelector('.contacts-left').textContent)`);
  assert.deepEqual(await app.run('return window.__saved'), ['lista-revision.csv']);
  await calm();
  await press('Quitar');
  await app.until(`!document.querySelector('.contacts-left')`);
  assert.deepEqual(await left(), []);

  // Descartar pide confirmación.
  await keep('canal-web');
  await archive('canal-web');
  await app.until(`document.querySelector('.contacts-left')`);
  await calm();
  await press('Descartar');
  await app.until(`document.activeElement.textContent.trim() === 'No, conservarla'`);
  assert.deepEqual(await left(), ['canal-web']);
  await calm();
  await press('Descartar todo');
  await app.until(`!document.querySelector('.contacts-left')`);
  assert.deepEqual(await left(), []);
});

test('un borrador propio se abre para escribir y se exporta', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche', 1280);
  t.after(app.close);
  await app.press(CTRL, '2');
  await app.until(`__frame.store.channel?.id === 'canal-redactor'`);
  await app.run(`__frame.store.pagesChannel = 'canal-redactor'`);
  const button = (label: string) => `[...document.querySelectorAll('button')].find((b) => b.textContent.trim() === '${label}')`;
  await app.until(button('Crear borrador Markdown'));
  await app.run(`${button('Crear borrador Markdown')}.click()`);
  await app.until(`document.querySelector('#document-draft-text')`);
  // Sin pulsar en el texto: lo primero que se teclea ya cuenta.
  for (const letter of 'Hola a todos') await app.press(letter);
  assert.equal(await app.run(`return document.querySelector('#document-draft-text').textContent.trim()`), 'Hola a todos');
  await app.run(`document.querySelector('.export summary').click(); ${button('Exportar revisión a DOCX')}.click()`);
  await app.until(`/DOCX guardado/.test(document.querySelector('.draft .notice')?.textContent)`);
  assert.deepEqual(await app.run('return __frame.exported.map((r) => [r.revision, r.markdown.trim()])'), [[1, 'Hola a todos']]);
  await app.capture('borrador-propio');
});

test('salir de la ficha de un bot con cambios pregunta antes', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche&escritorio', 1280);
  t.after(app.close);
  const NAME = 'input[maxlength="40"]';
  const question = `document.querySelector('dialog.closing[open]')`;
  const press = (label: string) => app.run(`[...${question}.querySelectorAll('button')].find((b) => b.textContent.trim() === '${label}').click()`);
  const rename = (name: string) => app.run(`const i = document.querySelector('${NAME}'); i.value = '${name}'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
  const conversations = () => app.run(`document.querySelector('.rail-item[aria-label^="Conversaciones"]').click()`);
  const sheet = () => app.run(`__frame.store.view = { kind: 'agent', botId: 'redactor' }`);

  // Sin cambios no se pregunta.
  await sheet();
  await app.until(`document.querySelector('${NAME}')`);
  await conversations();
  await app.until(`__frame.store.view.kind === 'chat'`);
  assert.equal(await app.run(`return !!${question}`), false);

  await sheet();
  await app.until(`document.querySelector('${NAME}')`);
  await rename('Redactora');
  await app.until(`document.querySelector('.saved.dirty')`);
  await conversations();
  await app.until(question);
  assert.equal(await app.run('return __frame.store.view.kind'), 'agent');
  assert.match(await app.run(`return ${question}.textContent`), /¿Guardar los cambios de Redactor\?/);
  await app.capture('salir-sin-guardar');
  await press('Seguir editando');
  await app.until(`!${question}`);
  assert.equal(await app.run(`return document.querySelector('${NAME}').value`), 'Redactora');

  // Cerrar la ventana con la ficha a medias también se pregunta.
  await app.run('void __frame.closeWindow()');
  await app.until(question);
  assert.equal(await app.run('return __frame.destroyed()'), 0);
  assert.match(await app.run(`return ${question}.textContent`), /ficha de Redactor/);
  await press('Seguir editando');
  await app.until(`!${question}`);

  await conversations();
  await app.until(question);
  await press('Salir sin guardar');
  await app.until(`__frame.store.view.kind === 'chat' && !${question}`);
  assert.equal(await app.run(`return __frame.store.botById('redactor').name`), 'Redactor');

  // «Guardar y salir» guarda y lleva a donde se iba.
  await sheet();
  await app.until(`document.querySelector('${NAME}')`);
  await rename('Redactora');
  await app.until(`document.querySelector('.saved.dirty')`);
  await app.run(`document.querySelector('.rail-item[aria-label^="Tareas"]').click()`);
  await app.until(question);
  await press('Guardar y salir');
  await app.until(`__frame.store.view.kind === 'tasks' && !${question}`);
  assert.equal(await app.run(`return __frame.store.botById('redactor').name`), 'Redactora');
});

const time = `new Date(Date.now() + 3_600_000).toLocaleTimeString('es-ES', { hour: '2-digit' })`;

test('al llegar al límite de uso se dice por qué se espera y hasta cuándo', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche', 1280);
  t.after(app.close);
  await app.press(CTRL, '2');
  await app.until(`__frame.store.channel?.id === 'canal-redactor'`);
  // El límite llega antes que el acuse del envío: aún no hay burbuja donde ponerlo.
  await app.run(`const { send, waitEntry } = __frame;
    send({ type: 'bot_state_changed', bot_id: 'redactor', state: 'sleeping' });
    send({ type: 'timeline_entry', entry: waitEntry('t-1') });
    send({ type: 'tool_activity', message_id: 't-1', bot_id: 'redactor', tool: 'engine_usage_limit', detail: 'límite' });
    send({ type: 'message_delta', message_id: 't-1', channel_id: 'canal-redactor', bot_id: 'redactor', delta: '' });`);
  await app.until(`document.querySelector('[data-msg="t-1"] .usage-wait')`);
  const shown = await app.run<string>(`return document.querySelector('[data-msg="t-1"]').textContent`);
  assert.match(shown, /límite de uso/);
  assert.match(shown, new RegExp(`Redactor seguirá por su cuenta a las ${await app.run(`return ${time}`)}:`));
  assert.doesNotMatch(shown, /Pensando|engine_usage_limit/);
  await app.capture('limite');
  // Al reiniciarse, vuelve a lo de siempre.
  await app.run(`__frame.send({ type: 'timeline_entry', entry: __frame.waitEntry('t-1', 'Reiniciado el límite: sigue el turno.') })`);
  await app.until(`!document.querySelector('.usage-wait')`);
});

test('el límite de uso también se dice al volver a abrir la app', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche&dormido', 1280);
  t.after(app.close);
  await app.press(CTRL, '2');
  await app.until(`document.querySelector('[data-msg="turno-dormido"]')`);
  await app.until(`/seguirá por su cuenta a las \\d/.test(document.querySelector('[data-msg="turno-dormido"] .usage-wait')?.textContent)`);
  await app.capture('limite-tras-reabrir');
});

test('un fallo conocido se explica una vez, con el original plegado; uno raro se ve entero', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche', 1280);
  t.after(app.close);
  await app.press(CTRL, '2');
  await app.until(`__frame.store.channel?.id === 'canal-redactor'`);
  const fail = (id: string, raw: string, reason: string) => app.run(`__frame.send({ type: 'error', message_id: '${id}', bot_id: 'redactor', message: '${raw}' });
    __frame.send({ type: 'message_created', message: { id: '${id}', channel_id: 'canal-redactor', author: { kind: 'system' }, retryable: true,
      in_reply_to: 'm-0', created_at_ms: Date.now(), text: 'El turno de Redactor terminó sin respuesta: ' + ${JSON.stringify(reason)} } });`);
  const RAW = 'fake: error sending request: Could not resolve host';
  await fail('f-1', RAW, `no se ha podido conectar con la IA. Revisa tu conexión a internet.\n\nMensaje original: ${RAW}`);
  await app.until(`document.querySelector('[data-msg="f-1"] details.original-error')`);
  assert.equal(await app.run(`return document.querySelector('[data-msg="f-1"] details').open`), false);
  assert.match(await app.run(`return document.querySelector('[data-msg="f-1"] details').textContent`), /Could not resolve host/);
  // Con la burbuja ya puesta, el mismo cambio.
  await app.run(`__frame.send({ type: 'message_delta', message_id: 'f-2', channel_id: 'canal-redactor', bot_id: 'redactor', delta: '' })`);
  await app.until(`document.querySelector('[data-msg="f-2"]')`);
  await fail('f-2', RAW, `no se ha podido conectar con la IA. Revisa tu conexión a internet.\n\nMensaje original: ${RAW}`);
  await app.until(`document.querySelector('[data-msg="f-2"] .err details.original-error')`);
  // Fallo rápido: el error llega antes que la burbuja, y esta antes que el aviso (o al revés).
  const orders = { 'g-1': ['error', 'burbuja', 'aviso'], 'g-2': ['error', 'aviso', 'burbuja'], 'g-3': ['burbuja', 'aviso', 'error'], 'g-4': ['error', 'burbuja'] };
  for (const [id, order] of Object.entries(orders)) {
    await app.run(`const send = {
      error: () => __frame.send({ type: 'error', message_id: '${id}', bot_id: 'redactor', message: '${RAW}' }),
      burbuja: () => __frame.send({ type: 'message_delta', message_id: '${id}', channel_id: 'canal-redactor', bot_id: 'redactor', delta: '' }),
      aviso: () => __frame.send({ type: 'message_created', message: { id: '${id}', channel_id: 'canal-redactor', author: { kind: 'system' },
        in_reply_to: 'm-0', created_at_ms: Date.now(), text: 'El turno de Redactor terminó sin respuesta: revisa la conexión.\\n\\nMensaje original: ${RAW}' } }),
    }; for (const step of ${JSON.stringify(order)}) send[step]();`);
    await app.until(`((el) => el && !/Pensando/.test(el.textContent) && /${id === 'g-4' ? 'Could not resolve' : 'sin respuesta: revisa|responder: '}/.test(el.textContent)
      && el.querySelector('.retry'))(document.querySelector('[data-msg="${id}"]'))`);
  }
  await fail('f-3', 'fallo raro', 'fallo raro');
  await app.until(`/sin respuesta: fallo raro/.test(document.querySelector('[data-msg="f-3"]')?.textContent)`);
  await app.capture('fallos');
  // Pasado el plazo de cortesía, el rojo de abajo no repite lo que ya está en el chat…
  await new Promise((resolve) => setTimeout(resolve, 1800));
  assert.equal(await app.run('return __frame.store.notice'), null);
  // … pero un error sin aviso en el chat no se pierde.
  await app.run(`__frame.send({ type: 'error', message_id: 'f-4', bot_id: 'redactor', message: 'sin aviso' })`);
  await app.until(`__frame.store.notice === 'sin aviso'`);
});

test('salir de un agente nuevo a medio escribir también pregunta', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche&escritorio', 1280);
  t.after(app.close);
  const question = `document.querySelector('dialog.closing[open]')`;
  const field = `document.querySelector('input[maxlength="40"]')`;
  const conversations = () => app.run(`document.querySelector('.rail-item[aria-label^="Conversaciones"]').click()`);
  const press = (label: string) => app.run(`[...${question}.querySelectorAll('button')].find((b) => b.textContent.trim() === '${label}').click()`);
  const form = async () => {
    await app.run(`__frame.store.view = { kind: 'agent', botId: null }`);
    await app.until(`document.querySelector('.tcard')`);
    await app.run(`document.querySelector('.tcard').click()`);
    await app.until(field);
  };
  // Elegir plantilla sin escribir nada no es trabajo que perder.
  await form();
  await conversations();
  await app.until(`__frame.store.view.kind === 'chat'`);

  await form();
  await app.run(`const i = ${field}; i.value = 'Bruma'; i.dispatchEvent(new Event('input', { bubbles: true }))`);
  await conversations();
  await app.until(question);
  assert.match(await app.run(`return ${question}.textContent`), /¿Salir sin crear el agente\?/);
  assert.equal(await app.run('return document.activeElement.textContent.trim()'), 'Seguir editando');
  await app.capture('salir-sin-crear');
  await press('Seguir editando');
  await app.until(`!${question}`);
  assert.equal(await app.run(`return ${field}.value`), 'Bruma');
  await app.run('void __frame.closeWindow()');
  await app.until(question);
  assert.match(await app.run(`return ${question}.textContent`), /agente nuevo/);
  await press('Seguir editando');
  await app.until(`!${question}`);
  await conversations();
  await app.until(question);
  await press('Salir sin crearlo');
  await app.until(`__frame.store.view.kind === 'chat' && !${question}`);
});

test('el enlace a un archivo tuyo que nombra el bot abre tu adjunto', { timeout: 60_000 }, async (t) => {
  if (skip) return t.skip(skip);
  const app = await open('piel=noche', 1280);
  t.after(app.close);
  await app.press(CTRL, '2');
  await app.until(`__frame.store.channel?.id === 'canal-redactor'`);
  await app.run(`window.opened = [];
    const bridge = window.__TAURI_INTERNALS__, before = bridge.invoke;
    bridge.invoke = (cmd, args, options) => cmd === 'open_bot_library_file' ? Promise.reject('no se encuentra el fichero de la biblioteca')
      : cmd === 'open_attachment' ? (window.opened.push(args.id), Promise.resolve()) : before(cmd, args, options);
    const say = (id, author, text, attachments) => __frame.send({ type: 'message_created', message: { id, channel_id: 'canal-redactor', author, text, attachments, created_at_ms: Date.now() } });
    say('n-1', { kind: 'human' }, 'Mira esto', [{ id: 'adj-1', name: 'contrato.pdf', mime: 'application/pdf', size: 9, kind: 'file' }]);
    say('n-2', { kind: 'bot', bot_id: 'redactor' }, 'He leído \`contrato.pdf\` y falta \`anexo.pdf\`.');`);
  const link = (name: string) => `[...document.querySelectorAll('[data-msg="n-2"] button[data-library-path]')].find((b) => b.dataset.libraryPath === '${name}')`;
  await app.until(link('contrato.pdf'));
  await app.run(`${link('contrato.pdf')}.click()`);
  await app.until(`window.opened.length`);
  assert.deepEqual(await app.run('return window.opened'), ['adj-1']);
  await app.run(`${link('anexo.pdf')}.click()`);
  await app.until(`/No encuentro «anexo\\.pdf»/.test(__frame.store.conversationNotices["canal-redactor"])`);
  await app.capture('enlace-sin-archivo');
});
