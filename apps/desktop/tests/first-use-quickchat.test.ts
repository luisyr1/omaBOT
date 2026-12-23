import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { pathToFileURL } from 'node:url';
import { build } from 'vite';

async function exercise({ start, tick, api, emit }, scenario) {
  const check = (ok, reason) => { if (!ok) throw Error(reason); };
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const front = { id: 'a', name: 'Faro', is_front: true };
  const direct = { id: 'b', name: 'Nube', channel_id: 'dm-b' };
  localStorage.setItem('omabot.rapido.ultimoBot', direct.id);
  let team = [front, direct];
  const calls = [];
  const first = Promise.withResolvers();
  const retry = Promise.withResolvers();
  const body = 'Primer mensaje\ncon dos líneas';
  const saved = { id: 'm', channel_id: 'dm-b', text: body, author: { kind: 'user' } };
  Object.assign(api, {
    connection: async () => ({ state: 'connected' }),
    listBots: async () => team,
    listChannels: async () => [{ id: 'general', name: 'general' }, { id: 'dm-b' }],
    botStates: async () => [], listQuestions: async () => [], quickTake: async () => null,
    listTemplates: async () => ({ templates: [], groups: [] }),
    listMessages: async id => id === 'dm-b' && calls.length ? [saved] : [],
    sendMessage(id, text, files, mode, { clientId }) {
      calls.push({ id, text, clientId });
      return calls.length === 1 ? first.promise : retry.promise;
    },
  });
  start();
  await settle();
  const input = document.querySelector('textarea');
  const send = document.querySelector('.send');
  const notice = () => document.querySelector('.notice')?.textContent ?? '';
  const recipient = () => document.querySelector('.names strong').textContent;
  const enter = () => input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
  const connect = async state => {
    await emit('omabot:connection', { state });
    await settle();
  };
  const write = async value => {
    input.value = value;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await tick();
  };
  if (scenario === 'tab') {
    // Tab y Mayús+Tab solo navegan: ni con el editor vacío ni con borrador cambian de bot.
    const tab = async shiftKey => {
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', shiftKey, bubbles: true, cancelable: true }));
      await tick();
    };
    check(recipient() === 'Faro', 'destino inicial');
    await tab(false);
    check(recipient() === 'Faro', 'Tab con el editor vacío cambió de bot');
    await write(body);
    await tab(false);
    await tab(true);
    check(recipient() === 'Faro' && input.value === body, 'Tab con borrador cambió de bot o perdió el texto');
    enter();
    await tick();
    check(calls.length === 1 && calls[0].id === 'general' && calls[0].text === body, 'Intro no envió a Faro');
    first.resolve({ delivery: 'queued' });
    await settle();
    check(calls.length === 1 && recipient() === 'Faro', 'envío duplicado o destino cambiado');
    // Solo el botón del otro bot cambia el destinatario.
    document.querySelector('.actions button').click();
    await tick();
    check(recipient() === 'Nube', 'el botón no cambió a Nube');
    // Un turno que falla deja de «pensar» y dice por qué, con el mensaje del motor plegado (#1668).
    await settle();
    await emit('omabot:event', { type: 'message_delta', message_id: 'f', channel_id: 'dm-b', bot_id: 'b', delta: '' });
    await settle();
    check(document.body.textContent.includes('Pensando…'), 'no hay burbuja en marcha');
    await emit('omabot:event', { type: 'message_created', message: { id: 'f', channel_id: 'dm-b', author: { kind: 'system' }, created_at_ms: 1,
      text: 'El turno de Nube terminó sin respuesta: revisa la conexión.\n\nMensaje original: dns error' } });
    await settle();
    const failure = document.querySelector('.system');
    check(!document.body.textContent.includes('Pensando…') && failure?.textContent.includes('revisa la conexión'), 'el fallo no se ve');
    check(failure.querySelector('details:not([open])')?.textContent.includes('dns error'), 'falta el original plegado');
    // El error y el aviso pueden llegar antes que la burbuja; y si no hay aviso, tampoco se queda pensando.
    const event = (type, id, more) => emit('omabot:event', { type, message_id: id, bot_id: 'b', channel_id: 'dm-b', ...more });
    for (const order of [['error', 'burbuja', 'aviso'], ['error', 'aviso', 'burbuja'], ['error', 'burbuja']]) {
      const id = order.join('-');
      for (const step of order) {
        if (step === 'error') await event('error', id, { message: 'crudo ' + id });
        else if (step === 'burbuja') await event('message_delta', id, { delta: '' });
        else await emit('omabot:event', { type: 'message_created', message: { id, channel_id: 'dm-b', author: { kind: 'system' }, created_at_ms: 1, text: 'aviso ' + id } });
      }
      await new Promise(resolve => setTimeout(resolve, 1600));
      check(!document.body.textContent.includes('Pensando…'), 'sigue pensando: ' + id);
      check(document.body.textContent.includes((order.includes('aviso') ? 'aviso ' : 'crudo ') + id), 'no se ve el fallo: ' + id);
    }
    // Límite de uso con el turno ya esperando: al volver a leer la conversación se dice hasta cuándo.
    const entry = { id: 1, ts_ms: Date.now(), turn_id: 'dormido', kind: 'tool', tool: 'engine_usage_limit', duration_ms: 60000 };
    Object.assign(api, {
      botStates: async () => [{ bot_id: 'b', state: 'sleeping' }],
      channelHistory: async () => ({ messages: [], active_replies: [{ bot_id: 'b', turn_id: 'dormido' }] }),
      botTimeline: async () => ({ entries: [entry] }),
    });
    await emit('omabot:event', { type: 'bot_updated', bot: direct });
    await settle(); await settle(); await settle();
    check(/Nube seguirá por su cuenta a las \d/.test(document.querySelector('.wait')?.textContent), 'no dice hasta cuándo espera');
    await emit('omabot:event', { type: 'timeline_entry', entry: { ...entry, result: 'sigue' } });
    await settle();
    check(!document.querySelector('.wait'), 'sigue diciendo que espera');
    return;
  }
  document.querySelector('.actions button').click();
  await settle();
  async function checkLateAck(pending, attempts) {
    const edited = body + '\nAñadido para Nube';
    team = [front];
    await connect('connected');
    await write(edited);
    pending.resolve({ delivery: 'queued' });
    await settle();
    const checkBlocked = () => {
      enter();
      send.click();
      check(calls.length === attempts && send.disabled, 'el acuse tardío permitió otro envío');
      check(input.value === edited && recipient() === 'Nube', 'se perdió la edición o su destino');
    };
    checkBlocked();
    check(notice().includes('mensaje anterior está en cola') && notice().includes('borrador sigue sin enviar')
      && notice().includes('canal original de Nube'), 'el aviso confunde la cola con la edición pendiente');
    team = [front, { ...direct, channel_id: 'general' }];
    await emit('omabot:event', { type: 'bot_updated', bot: team[1] });
    await settle();
    checkBlocked();
    team = [front, direct];
    await emit('omabot:event', { type: 'bot_updated', bot: direct });
    await settle();
    check(!send.disabled && input.value === edited && calls.length === attempts, 'directo recuperado');
    check(notice().includes('borrador') && recipient() === 'Nube', 'la edición no es un reintento');
  }
  await write(body);
  if (scenario === 'envío conectado') {
    // Fuentes de texto del DOM. El placeholder solo prueba la ayuda del editor.
    const label = control => {
      const ids = control.getAttribute('aria-labelledby')?.trim();
      if (ids) return ids.split(/\s+/).map(id => document.getElementById(id)?.textContent).join(' ').trim();
      return control.getAttribute('aria-label')?.trim()
        || Array.from(control.labels, item => item.textContent.trim()).join(' ');
    };
    check(!input.closest('[hidden], [aria-hidden="true"]') && !send.closest('[hidden], [aria-hidden="true"]'),
      'controles ocultos del chat rápido');
    const editorLabel = label(input);
    check(editorLabel ? /mensaje|escrib/i.test(editorLabel) : input.placeholder.includes('Escribe a Nube'),
      'falta la etiqueta o la ayuda del editor');
    check((label(send) || send.textContent.trim()) === 'Enviar', 'nombre del botón de envío');
    // Foco y eventos sintéticos, sin simular el recorrido real de Tab.
    send.focus();
    check(document.activeElement === send, 'no se pudo enfocar Enviar');
    send.click();
    await tick();
    check(send.disabled && calls.length === 1 && calls[0].text === body, 'envío pendiente');
    input.focus();
    check(document.activeElement === input, 'Intro requiere foco en el editor');
    enter();
    send.click();
    await tick();
    check(calls.length === 1, 'se duplicó el envío pendiente');
    // Obliga al componente a recuperar el foco al recibir el acuse.
    input.blur();
    first.resolve({ delivery: 'queued' });
    await settle();
    check(document.activeElement === input && !input.disabled && !input.readOnly && input.value === '',
      'el editor no recuperó el foco listo para escribir');
    await write('Segundo borrador');
    check(input.value === 'Segundo borrador' && !send.disabled && calls.length === 1
      && document.activeElement === input, 'no se pudo continuar escribiendo con foco');
    return;
  }
  enter();
  enter();
  await connect('disconnected');
  check(input.disabled && send.disabled && input.value === body, 'borrador durante el corte');
  if (scenario === 'primer envío') return checkLateAck(first, 1);
  first.reject(Error('acuse perdido'));
  await settle();
  check(notice().includes('acuse perdido'), 'falta el error');
  enter();
  check(calls.length === 1 && calls[0].id === 'dm-b' && calls[0].clientId, 'primer envío');
  // El directo falta en la primera lectura. No reenviar al principal ni siquiera con Intro.
  team = [front];
  await connect('connected');
  enter();
  check(calls.length === 1 && send.disabled && input.value === body, 'reenvío al principal');
  check(recipient() === 'Nube' && notice().includes('no está disponible'), 'destino ausente');
  team = [front, { ...direct, channel_id: 'general' }];
  await emit('omabot:event', { type: 'bot_updated', bot: team[1] });
  await settle();
  enter();
  check(send.disabled && calls.length === 1, 'reenvío a otro canal');
  team = [front, direct];
  await emit('omabot:event', { type: 'bot_updated', bot: direct });
  await settle();
  check(input.value === body && !send.disabled && calls.length === 1, 'reintento manual');
  check(recipient() === 'Nube' && notice().includes('reintentarlo'), 'falta el aviso de reintento');
  send.click();
  enter();
  check(calls.length === 2 && calls[1].id === 'dm-b' && calls[1].text === body
    && calls[0].text === body && calls[1].clientId === calls[0].clientId, 'cambió el envío');
  await emit('omabot:event', { type: 'message_created', message: saved });
  if (scenario === 'reintento') {
    await connect('disconnected');
    return checkLateAck(retry, 2);
  }
  retry.resolve({ delivery: 'queued' });
  await settle();
  check(input.value === '' && document.querySelectorAll('.user').length === 1
    && document.querySelector('.user').textContent === body, 'duplicado o borrador sin limpiar');
  document.querySelector('.actions button').click();
  await tick();
  check(recipient() === 'Faro', 'selector bloqueado tras el acuse');
}

// Monta solo QuickChat, sin servidor ni ventana de Tauri.
const root = await mkdtemp(join(tmpdir(), 'quick-'));
after(() => rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }));
const bundle = await build({
  cacheDir: join(root, 'vite'),
  logLevel: 'error',
  plugins: [{
    name: 'quick-chat-test',
    load(id) {
      if (id === import.meta.filename) return `
        import QuickChat from '/src/lib/QuickChat.svelte';
        import { mount } from 'svelte';
        import { setLanguagePreference } from '/src/lib/i18n.ts';
        import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
        mockWindows('quick');
        mockIPC(() => null, { shouldMockEvents: true });
        export { emit } from '@tauri-apps/api/event';
        // Los textos que se comprueban son los españoles, sea cual sea el idioma del equipo.
        setLanguagePreference('es');
        export const start = () => mount(QuickChat, { target: document.body });
        export { tick } from 'svelte';
        export { api } from '/src/lib/api.ts';
      `;
      if (id.endsWith('/Mascot.svelte')) return '<span></span>';
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: import.meta.filename, name: 'QuickTest', formats: ['iife'] },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});
const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const css = output.find(item => item.fileName.endsWith('.css'))?.source;
const code = output.find(item => item.type === 'chunk')!.code;

for (const width of [480, 1280]) for (const scenario of [null, 'primer envío', 'reintento', 'envío conectado', 'tab']) {
  const description = scenario === 'envío conectado'
    ? 'evita duplicados y devuelve el foco al editor con eventos simulados'
    : scenario === 'tab'
    ? 'reserva Tab para navegar y cambia de bot solo con su botón'
    : 'conserva el destino ante ' + (scenario ? 'edición durante el ' + scenario : 'acuse perdido');
  test(`Chat rápido a ${width} px ${description}`, async t => {
    const script = code + `\n(${exercise})(QuickTest, ${JSON.stringify(scenario)})`;
    if (process.env.JSDOM === '1') {
      const { JSDOM } = createRequire(import.meta.url)('jsdom');
      const dom = new JSDOM('<!doctype html><body></body>', {
        url: 'https://prueba.invalid/', runScripts: 'outside-only', pretendToBeVisual: true,
      });
      t.after(() => dom.window.close());
      dom.window.innerWidth = width;
      dom.window.HTMLElement.prototype.scrollTo = () => {};
      await dom.window.eval(script);
      return;
    }
    const dir = await mkdtemp(join(root, 'page-'));
    await writeFile(join(dir, 'test.js'), script + `.then(() => parent.document.title = 'ok ' + innerWidth,
      error => parent.document.title = String(error));`);
    const page = join(dir, 'index.html');
    await writeFile(page, `<!doctype html><meta charset="utf-8">
      <iframe width="${width}" height="800" srcdoc='<style>${css}</style><body><script src="test.js"></script>'></iframe>`);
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
