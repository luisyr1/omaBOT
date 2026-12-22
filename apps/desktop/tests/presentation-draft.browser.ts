// Revisión de presentación con el componente real y puente fake, sin red ni datos reales.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';

test('PresentationDraft: comenta, edita, reordena, resuelve referencias obsoletas y envía solo al pedirlo', { timeout: 120_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') { t.skip('El entorno bloquea el puerto local que necesita la prueba'); return; }
      throw error;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    const driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } }, driver);
    const created = await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1280,800'] } } } });
    session = created.sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const execute = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const key = async (value: string) => command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }] });
    const tabTo = async (selector: string) => {
      for (let index = 0; index < 120; index++) {
        if (await execute(`return document.activeElement.matches(${JSON.stringify(selector)})`)) return;
        await key('\uE004');
      }
      throw new Error(`No se alcanzó con Tab: ${selector}`);
    };
    const find = async (selector: string) => (await command('POST', '/element', { using: 'css selector', value: selector }))[ELEMENT] as string;
    const value = async (selector: string, text: string) => {
      const element = await find(selector);
      await command('POST', `/element/${element}/clear`, {});
      await command('POST', `/element/${element}/value`, { text });
    };
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/presentation-draft.html` });
    await until(() => execute('return !!document.querySelector("#presentation-heading")'));
    await command('POST', '/window/rect', { width: 480, height: 800 });
    await execute('window.dispatchEvent(new Event("resize"))');
    assert.ok(await execute('return window.innerWidth') <= 500, 'la ventana es estrecha de verdad');
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true, 'la presentación cabe en 480 px');
    assert.equal(await execute('return [...document.querySelectorAll("button[aria-describedby]")].every(button => button.getAttribute("aria-describedby").split(" ").every(id => document.getElementById(id)))'), true, 'los botones repetidos enlazan descripciones accesibles');
    await execute('window.__pptxDownloads=0; URL.createObjectURL=()=>{window.__pptxDownloads++;return "blob:fake"}; URL.revokeObjectURL=()=>{}');

    await tabTo('.actions .btn');
    await key('\uE007');
    await until(() => execute('return document.querySelector("article").querySelector("h2").textContent === "Decisión solicitada"'));
    await value('article:nth-of-type(4) label:nth-of-type(2) input', 'Visitas cualificadas');
    await value('article:nth-of-type(4) label:nth-of-type(6) input', 'Revisar el alcance');
    await execute('document.querySelector("article:nth-of-type(4) select").value="reach"; document.querySelector("article:nth-of-type(4) select").dispatchEvent(new Event("change",{bubbles:true}))');
    await tabTo('article:nth-of-type(4) button.btn');
    await key('\uE007');
    await until(() => execute('return document.body.textContent.includes("Comentario guardado en el borrador local.")'));
    assert.equal(await execute('return document.activeElement === document.querySelector("article:nth-of-type(4) label:nth-of-type(6) input")'), true, 'tras añadir comentario el foco queda en el siguiente comentario');
    assert.equal(await execute('return window.__presentationDraftTest.calls.length'), 0, 'reordenar y comentar no envían nada');
    assert.equal(await execute('return window.__pptxDownloads'), 0, 'reordenar y comentar no descargan un archivo');

    // Un segundo comentario se añade y se elimina: el foco sigue en su diapositiva.
    assert.equal(await execute('return [...document.querySelectorAll(".presentation .sr-only")].every(node => node.offsetWidth <= 1)'), true, 'las descripciones accesibles no se ven en pantalla');
    await value('article:nth-of-type(4) label:nth-of-type(6) input', 'Comentario de más');
    await tabTo('article:nth-of-type(4) button.btn');
    await key('\uE007');
    await until(() => execute('return document.querySelectorAll("article:nth-of-type(4) button[aria-describedby^=remove-comment]").length === 2'));
    await tabTo('article:nth-of-type(4) p:last-of-type button[aria-describedby^=remove-comment]');
    await key('\uE007');
    await until(() => execute('return document.querySelectorAll("article:nth-of-type(4) button[aria-describedby^=remove-comment]").length === 1'));
    assert.equal(await execute('return document.activeElement === document.querySelector("article:nth-of-type(4) label:nth-of-type(6) input")'), true, 'tras eliminar un comentario el foco queda en su diapositiva');
    assert.equal(await execute('return document.querySelector("article:nth-of-type(4)").textContent.includes("Revisar el alcance")'), true, 'se elimina solo el comentario elegido');

    await value('article:nth-of-type(4) label:nth-of-type(2) input', 'Visitas orgánicas');
    await until(() => execute('return document.body.textContent.includes("Referencia obsoleta")'));
    assert.equal(await execute('return document.querySelector(".presentation > button.primary").disabled'), true, 'la referencia obsoleta bloquea el envío');
    assert.equal(await execute('return window.__presentationDraftTest.calls.length'), 0, 'editar no envía nada automáticamente');
    assert.equal(await execute('return window.__pptxDownloads'), 0, 'editar no descarga un archivo automáticamente');

    const target = await find('.stale-resolution select');
    await command('POST', `/element/${target}/value`, { text: 'Resultados · reach' });
    await tabTo('.stale-resolution button');
    await key('\uE007');
    await until(() => execute('return !document.body.textContent.includes("Resolver comentarios obsoletos")'));
    assert.equal(await execute('return document.activeElement === document.querySelector(".presentation > button.primary")'), true, 'tras reanclar, el foco llega al envío');
    await key('\uE007');
    await until(() => execute('return window.__presentationDraftTest.calls.length === 1'));
    assert.equal(await execute('return window.__presentationDraftTest.calls.length'), 1, 'se envía exactamente un mensaje');
    const sent = await execute('return window.__presentationDraftTest.calls[0]');
    assert.equal(sent.channel, 'canal-presentacion-fake', 'se usa el canal donde se abrió el borrador');
    assert.match(sent.text, /Visitas orgánicas/);
    assert.match(sent.text, /Revisar el alcance/);
    const payload = parseJsonObject(sent.text);
    const comment = payload.comments[0];
    assert.equal(comment.slideId, 'slide-results');
    assert.equal(comment.elementId, 'reach');
    assert.equal(comment.quote, 'Visitas orgánicas');
    assert.equal(comment.stale, false);
    assert.equal(await execute('return window.__pptxDownloads'), 0, 'enviar una revisión no descarga un archivo');
    assert.equal(await execute('return document.querySelector(".presentation > button.primary").disabled'), true, 'el envío queda bloqueado tras aceptar');
    assert.equal(await execute('return document.activeElement.matches("[role=status]")'), true, 'tras enviar, el foco queda en el resultado anunciado y nunca en body');
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true, 'el recorrido mantiene la vista sin desbordamiento a 480 px');
    assert.equal(await execute('return document.querySelector(".actions .btn.primary").textContent.includes("Descargar PPTX editable")'), true, 'la exportación requiere una acción explícita');
  } finally {
    if (session && driver?.exitCode === null) {
      try { const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7); if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' }); } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

function parseJsonObject(text: string): any {
  for (let start = text.indexOf('{'); start >= 0; start = text.indexOf('{', start + 1)) {
    let depth = 0;
    let inString = false;
    let escaped = false;
    for (let index = start; index < text.length; index++) {
      const character = text[index];
      if (inString) {
        if (escaped) escaped = false;
        else if (character === '\\') escaped = true;
        else if (character === '"') inString = false;
      } else if (character === '"') inString = true;
      else if (character === '{') depth++;
      else if (character === '}' && --depth === 0) {
        try { return JSON.parse(text.slice(start, index + 1)); } catch { break; }
      }
    }
  }
  throw new Error('El mensaje enviado no contiene un objeto JSON válido');
}

async function freePort(): Promise<number> {
  const server = createNetServer(); await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const address = server.address() as { port: number }; await new Promise<void>((resolve, reject) => server.close((error) => error ? reject(error) : resolve())); return address.port;
}
async function until<T>(probe: () => Promise<T | false | null>, process?: ReturnType<typeof spawn>): Promise<T> {
  const deadline = Date.now() + 15_000; let lastError: unknown;
  while (Date.now() < deadline) {
    if (process?.exitCode !== null && process?.exitCode !== undefined) throw new Error(`ChromeDriver terminó (${process.exitCode})`);
    try { const result = await probe(); if (result !== false && result !== null) return result as T; } catch (error) { lastError = error; }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`Se agotó la espera${lastError ? `: ${lastError}` : ''}`);
}
