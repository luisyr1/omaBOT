// Revisión Markdown con el componente real y puente fake: navegador, teclado y respuesta eco.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';

test('DocumentDraft: edición, ancla, envío único y eco fake con teclado en web', { timeout: 120_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }

  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  try {
    try {
      await vite.listen();
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') {
        t.skip('El entorno bloquea el puerto local que necesita la prueba de navegador');
        return;
      }
      throw error;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    const driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, {
        method,
        headers: { 'content-type': 'application/json' },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await waitUntil(async () => {
      try { return (await wd('GET', '/status')).ready; } catch { return false; }
    }, driver);
    const created = await wd('POST', '/session', {
      capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
        args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1280,800'],
      } } },
    });
    session = created.sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const execute = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const find = async (selector: string) => (await command('POST', '/element', { using: 'css selector', value: selector }))[ELEMENT] as string;
    const key = async (value: string) => command('POST', '/actions', {
      actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }],
    });
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/document-draft.html` });
    await waitUntil(() => execute('return !!document.querySelector("#document-draft-text")'));

    assert.deepEqual(await execute(`return [
      document.querySelector('#document-draft-text').labels[0].textContent.trim(),
      document.querySelector('#document-draft-note').labels[0].textContent.trim(),
    ]`), ['Markdown del borrador', 'Nota sobre el texto seleccionado'], 'los campos tienen etiquetas visibles');

    await execute(`const editor=document.querySelector('#document-draft-text');
      editor.value='Intro alfa beta.\\nAñadida.';
      editor.dispatchEvent(new Event('input',{bubbles:true}));
      editor.focus(); editor.setSelectionRange(6,10);`);
    await key('\uE004'); // Tab al campo de nota.
    assert.equal(await execute('return document.activeElement.id'), 'document-draft-note');
    const note = await find('#document-draft-note');
    await command('POST', `/element/${note}/value`, { text: 'Aclarar este punto' });
    await key('\uE004');
    assert.equal(await execute('return document.activeElement.textContent.trim()'), 'Comentar selección');
    await key('\uE007'); // Intro activa el control nativo.
    await waitUntil(() => execute('return document.querySelector(".comments")?.textContent.includes("Aclarar este punto")'));
    assert.equal(await execute('return window.__documentDraftTest.calls.length'), 0, 'editar y comentar no envían nada');

    await command('POST', '/window/rect', { width: 480, height: 800 });
    await execute('window.dispatchEvent(new Event("resize"))');
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true,
      'la vista de 480 px no desborda horizontalmente');
    await execute('location.reload()');
    await waitUntil(() => execute(`return document.querySelector('#document-draft-text')?.value === 'Intro alfa beta.\\nAñadida.'`));
    assert.equal(await execute('return document.querySelector(".comments")?.textContent.includes("Aclarar este punto")'), true,
      'la recarga recupera el texto y el comentario anclado del almacenamiento local');

    await execute("document.querySelector('#send-review-button').focus()");
    await key('\uE007');
    await waitUntil(() => execute('return window.__documentDraftTest.calls.length'));
    const actual = await execute('return window.__documentDraftTest.calls');
    assert.equal(actual.length, 1, 'se envía exactamente un mensaje');
    assert.equal(actual[0].channel, 'canal-origen', 'el destino es el canal donde se abrió el documento');
    const payload = JSON.parse(actual[0].text);
    assert.equal(payload.version, 2);
    assert.equal(payload.document_id, 'documento-prueba');
    assert.equal(payload.base_text, 'Intro alfa beta.\n');
    assert.equal(payload.edited_text, 'Intro alfa beta.\nAñadida.');
    assert.equal(payload.comments[0].quote, 'alfa');

    await execute("document.querySelector('[aria-labelledby=\"document-proposal-heading\"] button').focus()");
    await key('\uE007');
    await waitUntil(() => execute('return document.body.textContent.includes("La propuesta coincide con el texto enviado")'));
    assert.equal(await execute('return document.querySelector("#document-draft-text").value'), payload.edited_text,
      'la respuesta eco del fake se muestra como propuesta y no pisa el borrador');
    assert.equal(await execute('return window.__documentDraftTest.calls.length'), 1, 'leer la respuesta no reenvía nada');
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true,
      'la vista web no desborda horizontalmente');
  } finally {
    if (session && driver?.exitCode === null) {
      try {
        const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7);
        if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' });
      } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const address = server.address() as { port: number };
  await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  return address.port;
}

async function waitUntil<T>(probe: () => Promise<T | false | null>, process?: ReturnType<typeof spawn>): Promise<T> {
  const deadline = Date.now() + 15_000;
  let lastError: unknown;
  while (Date.now() < deadline) {
    if (process?.exitCode !== null && process?.exitCode !== undefined) throw new Error(`ChromeDriver terminó (${process.exitCode})`);
    try {
      const value = await probe();
      if (value !== false && value !== null) return value as T;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`Se agotó la espera${lastError ? `: ${lastError}` : ''}`);
}
