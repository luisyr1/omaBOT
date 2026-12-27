import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { build } from 'vite';

const root = await mkdtemp(join(tmpdir(), 'quickchat-editor-'));
after(() => rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }));
const bundle = await build({
  configFile: 'e2e/first-hour-gallery.vite.config.ts',
  cacheDir: join(root, 'vite'),
  logLevel: 'error',
  plugins: [{
    name: 'quickchat-editor',
    load(id) {
      if (id === import.meta.filename) return `
        import QuickChat from '/src/lib/QuickChat.svelte';
        import { mount } from 'svelte';
        import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
        mockWindows('quick');
        mockIPC((cmd, args) => {
          if (cmd === 'quick_cleaned') window.__cleaned.push({ args, capture: !!document.querySelector('.capture'), draft: document.querySelector('textarea')?.value });
          return null;
        }, { shouldMockEvents: true });
        export { emit } from '@tauri-apps/api/event';
        export { api } from '/src/lib/api.ts';
        export const start = () => mount(QuickChat, { target: document.body });
      `;
      if (id.endsWith('/Mascot.svelte')) return '<span></span>';
    },
  }],
  build: {
    write: false, target: 'esnext',
    lib: { entry: import.meta.filename, name: 'QuickTest', formats: ['iife'] },
    rollupOptions: { input: import.meta.filename, output: { inlineDynamicImports: true } },
  },
});

const output = (Array.isArray(bundle) ? bundle[0] : bundle).output;
const code = output.find(item => item.type === 'chunk')!.code;
const css = output.find(item => item.fileName.endsWith('.css'))?.source ?? '';

// CDP por tubería, sin puerto. Una orden cada vez, con mensajes separados por NUL.
function protocol(browser) {
  const replies = browser.stdio[4].setEncoding('utf8')[Symbol.asyncIterator]();
  let buffer = '';
  let id = 0;
  return async (method, params = {}, sessionId = undefined) => {
    browser.stdio[3].write(JSON.stringify({ id: ++id, method, params, sessionId }) + '\0');
    while (true) {
      while (!buffer.includes('\0')) {
        const chunk = await replies.next();
        assert.ok(!chunk.done, `Chromium cerró CDP durante ${method}`);
        buffer += chunk.value;
      }
      const end = buffer.indexOf('\0');
      const reply = JSON.parse(buffer.slice(0, end));
      buffer = buffer.slice(end + 1);
      if (reply.id !== id) continue;
      assert.ifError(reply.error);
      return reply.result;
    }
  };
}

// Árbol de accesibilidad de Chromium. No mide la locución de Orca ni el teclado físico.
for (const width of [480, 1280]) {
  test(`El editor del chat rápido conserva su nombre a ${width} px`, { timeout: 35000 }, async t => {
    const browser = spawn('chromium', [
      '--headless', '--no-sandbox', '--disable-background-networking', '--remote-debugging-pipe',
      `--user-data-dir=${join(root, String(width))}`, 'about:blank',
    ], { stdio: ['ignore', 'ignore', 'pipe', 'pipe', 'pipe'], timeout: 30000, killSignal: 'SIGKILL' });
    let errors = '';
    browser.stderr.setEncoding('utf8').on('data', chunk => errors += chunk);
    const exited = new Promise(resolve => {
      browser.once('exit', resolve);
      browser.once('error', resolve);
    });
    async function closeBrowser() {
      browser.stdio[3].destroy();
      browser.stdio[4].destroy();
      browser.kill();
      const deadline = setTimeout(() => browser.kill('SIGKILL'), 2000);
      await exited;
      clearTimeout(deadline);
      browser.stderr.destroy();
    }
    t.after(closeBrowser);
    // Si Chromium no arranca, también puede cerrar el extremo de escritura.
    browser.stdio[3].on('error', () => browser.kill());
    const send = protocol(browser);
    let target;
    try {
      await once(browser, 'spawn');
      target = await send('Target.createTarget', { url: 'about:blank' });
    } catch (error) {
      await closeBrowser();
      if (error.code === 'ENOENT' || /(?:setsockopt|shutdown): Operation not permitted/.test(errors)) {
        return t.skip('Chromium no está disponible o el entorno bloquea su arranque');
      }
      throw error;
    }
    const { sessionId } = await send('Target.attachToTarget', { ...target, flatten: true });
    const cdp = (method, params = {}) => send(method, params, sessionId);
    await cdp('Emulation.setDeviceMetricsOverride', { width, height: 800, deviceScaleFactor: 1, mobile: false });
    async function evaluate(expression) {
      const { result, exceptionDetails } = await cdp('Runtime.evaluate', {
        expression, returnByValue: true, awaitPromise: true,
      });
      assert.ok(!exceptionDetails, result.description);
      return result.value;
    }
    assert.equal(await evaluate('innerWidth'), width);
    await evaluate(code + `
      document.head.appendChild(document.createElement('style')).textContent = ${JSON.stringify(css)};
      window.__cleaned = []; window.__sends = []; window.__hides = 0; window.__stops = 0;
      Object.defineProperty(window, 'localStorage', { configurable: true, value: { getItem: () => 'b' } });
      Object.assign(QuickTest.api, {
        connection: async () => ({ state: 'connected' }),
        listBots: async () => [{ id: 'a', name: 'Faro', is_front: true }, { id: 'b', name: 'Nube', channel_id: 'nube' }],
        listChannels: async () => [{ id: 'general', name: 'general' }, { id: 'nube', name: 'nube' }],
        botStates: async () => [], listQuestions: async () => [], listMessages: async () => [],
        quickTake: async () => null, listTemplates: async () => ({ templates: [], groups: [] }),
        quickHide: async () => { window.__hides++; },
        stop: async () => { window.__stops++; return { turn_ids: [] }; },
        sendMessage: async (...args) => { window.__sends.push(args); return { delivery: 'queued' }; },
      });
      QuickTest.start();
      void 0;
    `);
    async function check(value, connected) {
      const state = await evaluate(`new Promise(resolve => setTimeout(resolve, 0)).then(() => {
        const { value, disabled, placeholder } = document.querySelector('.composer textarea');
        return { value, disabled, placeholder };
      })`);
      assert.deepEqual(state, {
        value, disabled: !connected,
        placeholder: connected ? 'Escribe a Faro… (Intro envía, Mayús+Intro salto de línea)' : 'Sin conexión',
      });
      const { root } = await cdp('DOM.getDocument');
      const { nodeId } = await cdp('DOM.querySelector', { nodeId: root.nodeId, selector: '.composer textarea' });
      const { nodes } = await cdp('Accessibility.getPartialAXTree', { nodeId, fetchRelatives: false });
      assert.equal(nodes[0].role.value, 'textbox');
      assert.equal(nodes[0].name.value, 'Mensaje del chat rápido');
    }
    await check('', true);
    await evaluate(`
      const input = document.querySelector('.composer textarea');
      input.value = 'Borrador';
      input.dispatchEvent(new Event('input', { bubbles: true }));
    `);
    await check('Borrador', true);
    await evaluate("QuickTest.emit('omabot:connection', { state: 'disconnected' })");
    await check('Borrador', false);
    await evaluate("QuickTest.emit('omabot:connection', { state: 'connected' })");
    await check('Borrador', true);
    const bounds = await evaluate(`(async () => {
      document.querySelector('.composer button').click();
      await new Promise(resolve => setTimeout(resolve, 0));
      const source = document.createElement('canvas');
      source.width = source.height = 8;
      const ctx = source.getContext('2d');
      ctx.fillStyle = 'white'; ctx.fillRect(0, 0, 8, 8);
      const blob = await new Promise(resolve => source.toBlob(resolve, 'image/png'));
      window.__synthetic = blob;
      const files = new DataTransfer();
      files.items.add(new File([blob], 'sintetica.png', { type: 'image/png' }));
      const input = document.querySelector('input[type=file]');
      input.files = files.files;
      input.dispatchEvent(new Event('change', { bubbles: true }));
      const deadline = Date.now() + 5000;
      while (Date.now() < deadline) {
        const c = document.querySelector('.capture canvas');
        if (c && !c.hidden && c.getContext('2d').getImageData(1, 1, 1, 1).data[0] === 255) break;
        await new Promise(resolve => setTimeout(resolve, 20));
      }
      const canvas = document.querySelector('.capture canvas');
      if (canvas.hidden || canvas.getContext('2d').getImageData(1, 1, 1, 1).data[0] !== 255) throw new Error('No se cargó la imagen sintética');
      const bounds = canvas.getBoundingClientRect();
      return { x: bounds.left, y: bounds.top, width: bounds.width, height: bounds.height };
    })()`);
    await cdp('Input.dispatchMouseEvent', { type: 'mousePressed', x: bounds.x + 1, y: bounds.y + 1, button: 'left', clickCount: 1 });
    await cdp('Input.dispatchMouseEvent', { type: 'mouseReleased', x: bounds.x + bounds.width / 2, y: bounds.y + bounds.height / 2, button: 'left', clickCount: 1 });
    const capture = await evaluate(`({ pixel: [...document.querySelector('.capture canvas').getContext('2d').getImageData(1, 1, 1, 1).data], disabled: document.querySelector('.composer .send').disabled })`);
    assert.deepEqual(capture, { pixel: [0, 0, 0, 255], disabled: true });
    await evaluate(`document.querySelector('textarea').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); document.querySelector('.composer .send').click()`);
    assert.deepEqual(await evaluate('window.__sends'), []);
    assert.equal(await evaluate("document.querySelector('textarea').value"), 'Borrador');
    await evaluate("window.__retainedCanvas = document.querySelector('.capture canvas'); QuickTest.emit('omabot:rapido-limpiar', null)");
    assert.deepEqual(await evaluate(`new Promise(resolve => setTimeout(() => resolve({ capture: !!document.querySelector('.capture'), width: window.__retainedCanvas.width, height: window.__retainedCanvas.height, draft: document.querySelector('textarea').value, cleaned: window.__cleaned }), 20))`), { capture: false, width: 0, height: 0, draft: 'Borrador', cleaned: [] });
    await evaluate(`(async () => {
      document.querySelector('.composer button').click();
      await new Promise(resolve => setTimeout(resolve, 0));
      const transfer = new DataTransfer();
      transfer.items.add(new File([window.__synthetic], 'sintetica.png', { type: 'image/png' }));
      const picker = document.querySelector('input[type=file]');
      picker.files = transfer.files;
      picker.dispatchEvent(new Event('change', { bubbles: true }));
      const deadline = Date.now() + 5000;
      while (Date.now() < deadline) {
        const canvas = document.querySelector('.capture canvas');
        if (!canvas.hidden && canvas.width === 8) return;
        await new Promise(resolve => setTimeout(resolve, 20));
      }
      throw new Error('No se cargó la imagen sintética');
    })()`);
    const replacing = await evaluate(`(() => {
      window.__realBitmap = window.createImageBitmap;
      window.createImageBitmap = () => new Promise((resolve, reject) => { window.__rejectBitmap = reject; });
      const transfer = new DataTransfer();
      transfer.items.add(new File([window.__synthetic], 'sustituta.png', { type: 'image/png' }));
      const picker = document.querySelector('input[type=file]');
      picker.files = transfer.files;
      picker.dispatchEvent(new Event('change', { bubbles: true }));
      const canvas = document.querySelector('.capture canvas');
      return { width: canvas.width, height: canvas.height };
    })()`);
    assert.deepEqual(replacing, { width: 0, height: 0 });
    await evaluate(`window.__rejectBitmap(new Error('fallo sintético')); window.createImageBitmap = window.__realBitmap`);
    assert.deepEqual(await evaluate(`new Promise(resolve => setTimeout(() => { const canvas = document.querySelector('.capture canvas'); resolve({ hidden: canvas.hidden, width: canvas.width, error: document.querySelector('.capture [role=alert]')?.textContent }); }, 20))`), { hidden: true, width: 0, error: 'No se pudo abrir la imagen.' });
    await evaluate(`document.querySelector('textarea').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); document.querySelector('.composer .send').click()`);
    assert.deepEqual(await evaluate('window.__sends'), []);
    assert.equal(await evaluate("document.querySelector('textarea').value"), 'Borrador');
    assert.equal(await evaluate("document.querySelector('.names strong').textContent"), 'Faro');
    await evaluate("QuickTest.emit('omabot:rapido-limpiar', '1')");
    const cleaned = await evaluate(`new Promise(resolve => setTimeout(() => resolve(window.__cleaned), 20))`);
    assert.deepEqual(cleaned, [{ args: { generation: '1' }, capture: false, draft: 'Borrador' }]);
    await evaluate(`document.querySelector('.composer button').click()`);
    await evaluate(`new Promise(resolve => setTimeout(resolve, 0))`);
    await evaluate(`(() => {
      window.__realBitmap = window.createImageBitmap;
      window.createImageBitmap = () => new Promise(resolve => { window.__finishBitmap = resolve; });
      const transfer = new DataTransfer();
      transfer.items.add(new File(['synthetic'], 'synthetic.png', { type: 'image/png' }));
      const picker = document.querySelector('input[type=file]');
      picker.files = transfer.files;
      picker.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await evaluate("Promise.all([QuickTest.emit('omabot:rapido-limpiar', null), QuickTest.emit('omabot:rapido-limpiar', '2')])");
    const beforeDecode = await evaluate(`(async () => {
      const deadline = Date.now() + 2000;
      while (window.__cleaned.length < 2 && Date.now() < deadline) {
        await new Promise(resolve => setTimeout(resolve, 20));
      }
      return { capture: !!document.querySelector('.capture'), draft: document.querySelector('textarea').value, cleaned: window.__cleaned };
    })()`);
    assert.deepEqual(beforeDecode, { capture: false, draft: 'Borrador', cleaned: [
      { args: { generation: '1' }, capture: false, draft: 'Borrador' },
      { args: { generation: '2' }, capture: false, draft: 'Borrador' },
    ] });
    await evaluate(`window.__closedBitmap = false; window.__finishBitmap({ close() { window.__closedBitmap = true; } }); window.createImageBitmap = window.__realBitmap`);
    assert.deepEqual(await evaluate(`new Promise(resolve => setTimeout(() => resolve({ closed: window.__closedBitmap, capture: !!document.querySelector('.capture'), draft: document.querySelector('textarea').value, cleaned: window.__cleaned }), 20))`), {
      closed: true, capture: false, draft: 'Borrador', cleaned: [
        { args: { generation: '1' }, capture: false, draft: 'Borrador' },
        { args: { generation: '2' }, capture: false, draft: 'Borrador' },
      ],
    });
    await evaluate("QuickTest.emit('omabot:event', { type: 'bot_state_changed', bot_id: 'a', state: 'working' })");
    await evaluate(`new Promise(resolve => setTimeout(resolve, 0))`);
    await evaluate("window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))");
    await evaluate("QuickTest.emit('omabot:rapido-limpiar', null)");
    await evaluate("QuickTest.emit('omabot:rapido-limpiar', '3')");
    await evaluate("window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))");
    assert.equal(await evaluate('window.__stops'), 0);
    await evaluate("QuickTest.emit('omabot:rapido-limpiar', null)");
    assert.deepEqual(await evaluate(`new Promise(resolve => setTimeout(() => resolve({ hides: window.__hides, stops: window.__stops }), 1700))`), { hides: 0, stops: 0 });
    await evaluate("QuickTest.emit('omabot:event', { type: 'bot_state_changed', bot_id: 'a', state: 'idle' })");
    await evaluate("document.querySelector('.composer button').click()");
    await evaluate(`new Promise(resolve => setTimeout(resolve, 0))`);
    await evaluate("[...document.querySelectorAll('header button')].find(button => button.textContent.trim() === 'Nube').click()");
    assert.deepEqual(await evaluate(`new Promise(resolve => setTimeout(() => resolve({ capture: !!document.querySelector('.capture'), draft: document.querySelector('textarea').value, recipient: document.querySelector('.names strong').textContent }), 20))`), { capture: false, draft: 'Borrador', recipient: 'Nube' });
    await evaluate("[...document.querySelectorAll('header button')].find(button => button.textContent.trim() === 'Faro').click()");
    await evaluate(`new Promise(resolve => setTimeout(resolve, 0))`);
    await evaluate("document.querySelector('.composer button').click()");
    await evaluate(`new Promise(resolve => setTimeout(resolve, 0))`);
    await evaluate("document.querySelector('.capture button').click()");
    assert.equal(await evaluate("new Promise(resolve => setTimeout(() => resolve(document.querySelector('.capture') === null), 0))"), true);
    assert.equal(await evaluate("document.querySelector('textarea').value"), 'Borrador');
    assert.equal(await evaluate("document.querySelector('.names strong').textContent"), 'Faro');
    await evaluate("document.querySelector('textarea').dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }))");
    assert.deepEqual(await evaluate("new Promise(resolve => setTimeout(() => resolve(window.__sends.map(args => args.slice(0, 3))), 20))"), [['general', 'Borrador', []]]);
  });
}
