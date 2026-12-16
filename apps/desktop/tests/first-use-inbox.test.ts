import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

async function checkInbox({ mount, unmount, tick, InboxView, api, store }, compact) {
  const find = selector => document.querySelector(selector);
  const errors = [];
  function check(ok, message) {
    if (!ok) errors.push(message);
  }
  function status(text) {
    check(find('header [role=status]').textContent.trim() === text, text);
    check(!document.body.textContent.includes('Nada pendiente.') || text === 'Nada pendiente.', 'Falso vacío');
    check(find('.inbox').scrollWidth <= find('.inbox').clientWidth, 'Desborde horizontal');
  }
  async function key(key) {
    const target = document.activeElement;
    const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true });
    target.dispatchEvent(event);
    // Un evento sintético no activa el botón como lo haría Intro en el navegador.
    if (key === 'Enter' && target.matches('button.main')) {
      check(!event.defaultPrevented, 'Intro cancelado en el botón principal');
      if (!event.defaultPrevented) target.click();
    }
    await tick();
  }
  const item = id => ({ kind: 'bot_error', key: 'error:' + id, bot_id: id, title: 'Aviso ' + id, created_at_ms: Date.now() });
  const opened = [];
  store.openBot = bot => opened.push(bot.id);
  store.connection = { state: 'connected', socket: '' };
  store.notify.enabled = false;
  store.bots = [{ id: 'a', name: 'Luna' }, { id: 'b', name: 'Sol' }];
  let read;
  api.attention = () => new Promise((resolve, reject) => {
    read = { send: (...items) => resolve({ items, unread: [] }), reject };
  });
  const view = mount(InboxView, { target: document.body, props: { compact, selectedKey: compact ? 'error:a' : null } });
  await tick();
  read.send();
  await tick();
  status('Nada pendiente.');
  check(!find('.list, .error'), 'Lista o error en vacío');
  const refresh = store.loadAttention();
  read.reject(Error('Fallo ficticio'));
  await refresh;
  await tick();
  status('No se pudo leer lo pendiente.');
  check(!find('.list'), 'Lista tras el error');
  const retry = find('.error button');
  retry.focus();
  retry.click();
  await tick();
  status('Cargando lo pendiente…');
  read.send(item('a'));
  await tick();
  status('1 cosa pendiente');
  const list = find('.list');
  check(document.activeElement === list, 'Foco perdido al reintentar');
  await key('Enter');
  list.focus();
  store.attention = [item('a'), item('b')];
  await tick();
  await key('ArrowDown');
  check(find('[aria-current] .title')?.textContent.includes('Sol'), 'Flecha a Sol');
  store.attention = [item('a'), item('b')];
  await tick();
  check(find('[aria-current] .title')?.textContent.includes('Sol'), 'El aviso inicial recuperó la selección');
  store.attention = [item('b')];
  await tick();
  check(find('[aria-current] .title')?.textContent.includes('Sol'), 'Selección perdida al retirar Luna');
  await key('Enter');
  store.attention = [item('a'), item('b')];
  await tick();
  await key('o');
  find('[aria-current] .actions button').focus();
  store.attention = [item('a')];
  await tick();
  check(document.activeElement === list, 'Foco perdido al retirar el botón de Sol');
  await key('Enter');
  store.attention = [];
  await tick();
  status('Nada pendiente.');
  check(!find('.list, .error, .actions'), 'Acciones en vacío');
  check(document.activeElement === find('header [role=status]'), 'Foco perdido al vaciar');
  check(!find('[aria-live]').textContent.includes('Aviso b'), 'Anuncio obsoleto');
  const outside = find('header button');
  outside.focus();
  store.attention = [item('a')];
  await tick();
  check(document.activeElement === outside, 'La llegada roba el foco');
  find('.list').focus();
  await key('Enter');
  check(opened.join() === 'a,b,b,a,a', 'Chats abiertos: ' + opened.join());
  for (const leave of [false, true]) {
    const update = store.loadAttention();
    read.reject(Error('Fallo al actualizar'));
    await update;
    await tick();
    const retryUpdate = find('.error button');
    retryUpdate.focus();
    retryUpdate.click();
    await tick();
    check(document.activeElement === find('header [role=status]'), 'Foco durante el reintento');
    if (leave) outside.focus();
    read.send(item('b'));
    await tick();
    check(document.activeElement === (leave ? outside : find('.list')), 'Foco tras actualizar, salida=' + leave);
    if (!leave) {
      opened.length = 0;
      await key('Enter');
      await key('o');
      check(opened.join() === 'b,b', 'Atajos tras actualizar');
    }
  }
  await unmount(view);

  store.bots = [...store.bots, { id: 'c', name: 'Mar' }];
  for (const choice of ['inicial', 'teclado', 'clic', 'clic y lista']) for (const shortcut of ['Enter', 'o']) {
    opened.length = 0;
    const scenario = choice + ' / ' + shortcut;
    function selected(id, step) {
      const current = document.querySelectorAll('[aria-current="true"]');
      check(current.length === 1 && current[0].dataset.attentionKey === 'error:' + id, scenario + ' / ' + step);
    }
    store.attention = [];
    const inbox = mount(InboxView, { target: document.body, props: { compact, selectedKey: 'error:a' } });
    await tick();
    read.send(item('b'), item('c'));
    await tick();
    const update = store.loadAttention();
    const list = find('.list');
    const byClick = choice === 'clic' || choice === 'clic y lista';
    const target = byClick ? find('[data-attention-key="error:c"] button.main') : list;
    target.focus();
    if (choice === 'teclado') await key('ArrowDown');
    if (byClick) target.click();
    await tick();
    selected(choice === 'inicial' ? 'b' : 'c', 'selección antes de la llegada');
    check(document.activeElement === target, scenario + ' / foco antes de la llegada');
    read.send(item('b'), item('a'), item('c'));
    await update;
    await tick();
    const expected = choice === 'inicial' ? 'a' : 'c';
    selected(expected, 'selección tras la llegada');
    check(document.activeElement === target, scenario + ' / foco tras la llegada');
    if (choice === 'clic y lista') {
      list.focus();
      check(document.activeElement === list, scenario + ' / foco devuelto a la lista');
    }
    check(opened.length === 0, scenario + ' / apertura antes del atajo');
    await key(shortcut);
    selected(expected, 'selección tras el atajo');
    const buttonEnter = choice === 'clic' && shortcut === 'Enter';
    check(buttonEnter ? opened.length === 0 : opened.length === 1 && opened[0] === expected,
      scenario + ' / aperturas: ' + JSON.stringify(opened));
    await unmount(inbox);
  }
  if (errors.length) throw Error(errors.join(' / '));
}

// Página aislada, sin servidor ni Tauri. El marco fija el ancho incluso a 480 px.
const root = await mkdtemp(join(tmpdir(), 'first-inbox-'));
after(() => rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }));
const bundle = await build({
  cacheDir: join(root, 'vite'),
  logLevel: 'error',
  plugins: [{
    name: 'inbox-test',
    load: id => id === import.meta.filename ? `
      export { mount, unmount, tick } from 'svelte';
      export { default as InboxView } from '/src/lib/InboxView.svelte';
      export { api } from '/src/lib/api.ts';
      export { store } from '/src/lib/store.svelte.ts';
    ` : null,
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: import.meta.filename, name: 'InboxTest', formats: ['iife'] },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const code = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;

for (const width of [480, 1280]) for (const compact of [false, true]) {
  test(`Te necesita ${compact ? 'compacta' : 'completa'} a ${width} px`, async t => {
    const script = code + `\n(${checkInbox})(InboxTest, ${compact})`;
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body></body>', {
        url: 'https://prueba.invalid/', runScripts: 'outside-only', pretendToBeVisual: true,
      });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;
      dom.window.HTMLElement.prototype.scrollIntoView = () => {};
      await dom.window.eval(script);
      return;
    }
    const dir = await mkdtemp(join(root, 'page-'));
    await writeFile(join(dir, 'test.js'), script + `.then(() => parent.document.title = 'ok ' + innerWidth,
      error => parent.document.title = String(error));`);
    await writeFile(join(dir, 'test.css'), css);
    const page = join(dir, 'index.html');
    await writeFile(page, `<!doctype html><meta charset="utf-8">
      <iframe width="${width}" height="800" srcdoc='<link rel="stylesheet" href="test.css"><body><script src="test.js"></script>'></iframe>`);
    const run = spawnSync('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--dump-dom',
      '--virtual-time-budget=5000', `--user-data-dir=${dir}/profile`, pathToFileURL(page).href,
    ], { encoding: 'utf8', timeout: 30000 });
    if (run.error?.code === 'ENOENT' || (run.status === null && run.stderr?.includes('setsockopt: Operation not permitted'))) {
      return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
    }
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.match(/<title>(.*?)<\/title>/)?.[1], 'ok ' + width);
  });
}
