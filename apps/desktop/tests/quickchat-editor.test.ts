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
        mockIPC(() => null, { shouldMockEvents: true });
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
      Object.assign(QuickTest.api, {
        connection: async () => ({ state: 'connected' }),
        listBots: async () => [{ id: 'a', name: 'Faro', is_front: true }],
        listChannels: async () => [{ id: 'general', name: 'general' }],
        botStates: async () => [], listQuestions: async () => [], listMessages: async () => [],
        quickTake: async () => null, listTemplates: async () => ({ templates: [], groups: [] }),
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
  });
}
