import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

// El mismo componente sigue montado cuando cambia el agente.
async function recover({ mount, tick, Library, api, store }) {
  const reads = [];
  api.botLibrary = id => new Promise((resolve, reject) => reads.push({ id, resolve, reject }));
  const opens = [];
  api.openUrl = () => new Promise((resolve, reject) => opens.push({ resolve, reject }));
  api.openBotLibraryFile = api.openUrl;
  const previews = [];
  api.botLibraryBytes = async id => {
    previews.push(id);
    return new TextEncoder().encode('Vista de uno').buffer;
  };
  store.current = 'uno';
  mount(Library, { target: document.body, props: { get botId() { return store.current; } } });
  const button = document.querySelector('.controls button');
  const alert = () => document.querySelector('[role=alert]');
  const empty = () => document.body.textContent.includes('Todavía no hay');
  const settle = async () => { await tick(); await tick(); await tick(); };
  async function loading(id) {
    await settle();
    if (reads.length !== 1 || reads[0].id !== id || !button.disabled || alert() || empty()
      || !document.querySelector('[role=status]')?.textContent.includes('Cargando ficheros')) {
      throw Error('Carga incorrecta de ' + id);
    }
    return reads.shift();
  }
  const blank = { files: [], links: [], limited: false };
  const delivery = {
    ...blank, links: [{ url: 'https://example.invalid/interno?dato=marca-ficticia', message_id: 'm' }],
    files: [{ file: { source: 'attachment', id: 'a' }, name: 'acta.txt', size: 12, message_id: 'm' }],
  };
  (await loading('uno')).reject(Error('fallo simulado'));
  await settle();
  button.focus();
  if (!alert()?.textContent.includes('Reintentar') || empty() || document.activeElement !== button
    || button.tabIndex < 0 || button.textContent.trim() !== 'Reintentar') {
    throw Error('Falta el reintento accesible tras el fallo. Botón: ' + button.textContent);
  }
  if (document.documentElement.scrollWidth > innerWidth) throw Error('Error fuera de pantalla');
  button.click();
  button.click();
  const retry = await loading('uno');
  button.click();
  retry.resolve(delivery);
  await settle();
  if (reads.length || alert() || !document.querySelector('.entry')?.textContent.includes('acta.txt')) {
    throw Error('No se recuperó la primera entrega en una sola lectura');
  }
  document.querySelector('.entry').click();
  await settle();
  const linkButton = () => document.querySelectorAll('.entry')[1];
  const fileButton = () => document.querySelector('.preview header button');
  const fileError = 'No se pudo abrir el fichero «acta.txt».';
  const linkError = 'No se pudo abrir el enlace.';
  const search = document.querySelector('input[type=search]');
  linkButton().click();
  search.value = '.txt';
  search.dispatchEvent(new Event('input'));
  await settle();
  if (linkButton() || opens.length !== 1) throw Error('El filtro debe ocultar el enlace pendiente');
  opens.shift().reject(Error('No se pudo iniciar el navegador para ' + delivery.links[0].url));
  await settle();
  if (alert()?.textContent !== linkError || document.body.textContent.includes('marca-ficticia')) {
    throw Error('El fallo del enlace debe omitir la URL y sus parámetros');
  }
  search.value = '';
  search.dispatchEvent(new Event('input'));
  await settle();

  for (const [type, getButton] of [['enlace', linkButton], ['fichero', fileButton]]) {
    getButton().click();
    button.click();
    (await loading('uno')).resolve(structuredClone(delivery));
    await settle();
    const target = getButton();
    target.click();
    if (opens.length !== 1) throw Error('Actualizar duplicó la apertura de ' + type);
    if (!target.disabled) throw Error('Actualizar reactivó el botón de ' + type);
    opens.shift().reject(Error('pendiente al actualizar'));
    await settle();
    const expected = type === 'fichero' ? fileError : linkError;
    if (alert()?.textContent !== expected) {
      throw Error('Actualizar ocultó el fallo de ' + type);
    }
    target.click();
    target.click();
    await settle();
    if (opens.length !== 1 || alert()) throw Error('Reintento duplicado tras actualizar');
    opens.shift().resolve();
    await settle();
  }
  const link = linkButton();
  const open = fileButton();
  for (const [first, last] of [[link, open], [open, link]]) {
    for (const result of ['failure', 'success', 'retry']) {
      first.click();
      last.click();
      open.click();
      await settle();
      if (opens.length !== 2 || !open.disabled || alert()) throw Error('Apertura duplicada o aviso pendiente');
      const [old, current] = opens.splice(0);
      const expected = last === open ? 'fichero' : 'enlace';
      if (result === 'success') current.resolve();
      else current.reject(Error('vigente'));
      await settle();
      const currentError = () => alert()?.textContent === (last === open ? fileError : linkError);
      if (result === 'success' ? alert() : !currentError()) throw Error('Resultado incorrecto de ' + expected);
      if (result === 'retry') {
        last.click();
        await settle();
        if (alert() || opens.length !== 1) throw Error('Reintento incorrecto de ' + expected);
        opens.shift().resolve();
        await settle();
      }
      if (first === open) {
        open.click();
        if (!open.disabled || opens.length) throw Error('El enlace desbloqueó el fichero pendiente');
      }
      old.reject(Error('anterior'));
      await settle();
      if (open.disabled || (result === 'failure' ? !currentError() : alert())) {
        throw Error('Fallo tardío tras abrir ' + expected + ' (' + result + ')');
      }
    }
  }
  link.click();
  button.click();
  const previous = await loading('uno');
  store.current = 'dos';
  const next = await loading('dos');
  if (document.querySelector('.entry') || !previews.length || previews.some(id => id !== 'uno')) {
    throw Error('Entrega de otro bot');
  }
  next.resolve(blank);
  previous.resolve(delivery);
  const previousLink = opens.shift();
  await settle();
  if (!empty() || alert() || document.querySelector('.entry')) throw Error('Respuesta tardía de otro bot');
  button.click();
  (await loading('dos')).reject(Error('fallo al actualizar'));
  await settle();
  if (empty() || !alert()) throw Error('Se mezclan biblioteca vacía y error');
  button.click();
  const late = await loading('dos');
  store.current = 'tres';
  (await loading('tres')).resolve(delivery);
  late.reject(Error('lectura anterior'));
  await settle();
  if (alert() || !document.querySelector('.entry') || document.querySelector('.preview header')) {
    throw Error('Aviso o selección heredados');
  }
  const nextLink = linkButton();
  nextLink.click();
  if (opens.length !== 1) throw Error('Otro bot bloqueó el mismo enlace');
  previousLink.reject(Error('enlace anterior'));
  await settle();
  if (alert() || !nextLink.disabled) throw Error('El otro bot alteró la apertura vigente');
  opens.shift().resolve();
  await settle();

  button.click();
  (await loading('tres')).resolve({
    ...blank,
    files: ['resumen.txt', 'agenda.txt'].map(name => ({
      file: { source: 'workspace', path: 'interno/' + name }, name, size: 12, message_id: null,
    })),
  });
  await settle();
  const [summary, agenda] = document.querySelectorAll('.entry');
  summary.click();
  await settle();
  fileButton().click();
  agenda.click();
  await settle();
  if (opens.length !== 1 || fileButton().disabled) throw Error('Selección con apertura pendiente incorrecta');
  opens.shift().reject(Error('detalle privado de interno/resumen.txt'));
  await settle();
  if (alert()?.textContent !== 'No se pudo abrir el fichero «resumen.txt».'
    || !document.querySelector('.preview header strong')?.textContent.includes('agenda.txt')) {
    throw Error('El aviso debe identificar solo el fichero que falló y conservar la selección');
  }
}

test('recupera Biblioteca tras un fallo con el puente ficticio', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'library-retry-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const bundle = await build({
    logLevel: 'error',
    plugins: [{
      name: 'library-retry',
      load: id => id === import.meta.filename ? `
        export { mount, tick } from 'svelte';
        export { default as Library } from '/src/lib/BotLibraryTab.svelte';
        export { api } from '/src/lib/api';
        export { store } from '/src/lib/store.svelte';
      ` : null,
    }],
    build: { write: false, lib: { entry: import.meta.filename, name: 'LibraryTest', formats: ['iife'] } },
  });
  const { output } = Array.isArray(bundle) ? bundle[0] : bundle;
  await writeFile(join(dir, 'test.css'), output.find(a => a.fileName.endsWith('.css')).source);
  const script = output.find(a => a.type === 'chunk').code;
  await writeFile(join(dir, 'test.js'), script + `
    (${recover})(LibraryTest).then(() => parent.document.title = 'OK ' + innerWidth,
      error => parent.document.title = String(error));`);
  for (const width of [480, 1280]) {
    await t.test(width + ' px', async t => {
      if (process.env.JSDOM === '1') {
        const { JSDOM } = createRequire(import.meta.url)('jsdom');
        const dom = new JSDOM('<!doctype html><body></body>', {
          url: 'https://prueba.invalid/', runScripts: 'outside-only', pretendToBeVisual: true,
        });
        t.after(() => dom.window.close());
        Object.assign(dom.window, { innerWidth: width, structuredClone, TextEncoder, TextDecoder });
        await dom.window.eval(script + `\n(${recover})(LibraryTest)`);
        return;
      }
      const page = join(dir, 'index.html');
      await writeFile(page, `<!doctype html><meta charset="utf-8">
        <iframe width="${width}" height="800" srcdoc='<link rel="stylesheet" href="test.css">
          <body><script src="test.js"></script>'></iframe>`);
      const run = spawnSync('chromium', [
        '--headless', '--disable-background-networking', '--disable-dev-shm-usage', '--dump-dom',
        '--user-data-dir=' + join(dir, 'profile'), pathToFileURL(page).href,
      ], { encoding: 'utf8', timeout: 20000 });
      if (run.error?.code === 'ENOENT' || run.stderr?.includes('setsockopt: Operation not permitted')) {
        return t.skip('Chromium ausente o bloqueado');
      }
      assert.equal(run.status, 0, run.stderr);
      assert.equal(run.stdout.match(/<title>(.*?)<\/title>/s)?.[1], 'OK ' + width);
    });
  }
});
