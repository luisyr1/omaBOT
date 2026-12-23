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
    const selectWithKeyboard = async (value: string, count: number) => command('POST', '/actions', {
      actions: [{ type: 'key', id: 'keyboard', actions: [
        { type: 'keyDown', value: '\uE008' },
        ...Array.from({ length: count }).flatMap(() => [
          { type: 'keyDown', value },
          { type: 'keyUp', value },
        ]),
        { type: 'keyUp', value: '\uE008' },
      ] }],
    });
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/document-draft.html` });
    await waitUntil(() => execute('return !!document.querySelector("#document-draft-text")'));

    assert.deepEqual(await execute(`return [
      document.querySelector('#document-draft-text').labels[0].textContent.trim(),
      document.querySelector('#document-draft-note').labels[0].textContent.trim(),
    ]`), ['Markdown del borrador', 'Nota sobre el texto seleccionado'], 'los campos tienen etiquetas visibles');

    await command('POST', '/window/rect', { width: 480, height: 800 });
    await execute('window.dispatchEvent(new Event("resize"))');
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true,
      'la pantalla del borrador no desborda horizontalmente a 480 px');

    await execute(`const editor=document.querySelector('#document-draft-text');
      editor.value='Intro alfa beta [^1].\\n\\n[^1]: https://ejemplo.test/fuente\\nAñadida.';
      editor.dispatchEvent(new Event('input',{bubbles:true}));
      editor.focus(); editor.setSelectionRange(11,11);`);
    await selectWithKeyboard('\uE014', 4); // Mayús + flecha derecha: selecciona «beta».
    assert.equal(await execute('return document.querySelector("#document-draft-text").value.slice(document.querySelector("#document-draft-text").selectionStart, document.querySelector("#document-draft-text").selectionEnd)'), 'beta',
      'la selección del comentario se puede crear con el teclado');
    await key('\uE004'); // Tab al campo de nota.
    assert.equal(await execute('return document.activeElement.id'), 'document-draft-note');
    const note = await find('#document-draft-note');
    await command('POST', `/element/${note}/value`, { text: 'Aclarar este punto' });
    await key('\uE004');
    assert.equal(await execute('return document.activeElement.textContent.trim()'), 'Comentar selección');
    await key('\uE007'); // Intro activa el control nativo.
    await waitUntil(() => execute('return document.querySelector(".comments")?.textContent.includes("Aclarar este punto")'));
    assert.equal(await execute('return window.__documentDraftTest.calls.length'), 0, 'editar y comentar no envían nada');
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true,
      'editar y comentar con Tab e Intro sigue disponible a 480 px');
    await execute('location.reload()');
    await waitUntil(() => execute(`return document.querySelector('#document-draft-text')?.value === 'Intro alfa beta [^1].\\n\\n[^1]: https://ejemplo.test/fuente\\nAñadida.'`));
    assert.equal(await execute('return document.querySelector(".comments")?.textContent.includes("Aclarar este punto")'), true,
      'la recarga recupera el texto y el comentario anclado del almacenamiento local');

    assert.equal(await execute("return [...document.querySelectorAll('button')].some(b=>b.textContent.includes('Exportar revisión a DOCX y PDF'))"), true,
      'la pantalla presenta una acción explícita para ambos formatos');
    await execute("[...document.querySelectorAll('button')].find(b=>b.textContent.includes('Exportar revisión a DOCX y PDF')).click()");
    await waitUntil(() => execute('return window.__documentDraftTest.exports.length === 2'));
    const paired = await execute('return window.__documentDraftTest.exports');
    assert.deepEqual(paired.map((call: any) => call.format), ['DOCX', 'PDF']);
    assert.equal(paired[0].input.revision, 5);
    assert.equal(paired[1].input.revision, 5, 'ambos formatos conservan la revisión fuente');
    assert.equal(paired[0].input.markdown, paired[1].input.markdown, 'los dos reciben el mismo borrador revisado');
    assert.deepEqual(paired[0].input.allowedOrigins, ['https://ejemplo.test']);
    assert.deepEqual(paired[1].input.allowedOrigins, paired[0].input.allowedOrigins, 'ambos reciben las mismas citas permitidas');
    assert.equal(paired[0].input.comments[0].quote, 'beta', 'DOCX conserva la cita seleccionada con el teclado');
    assert.ok(await execute('return document.body.textContent.includes("guardados en la Biblioteca")'), 'el éxito anuncia las versiones de Biblioteca');
    assert.deepEqual(await execute('return window.__documentDraftTest.library'), ['/biblioteca/informe.docx', '/biblioteca/informe.pdf'],
      'la Biblioteca guarda el par completo');
    assert.equal(await execute('return [...document.querySelectorAll("button")].some(b=>b.textContent.includes("Abrir DOCX") || b.textContent.includes("Abrir PDF"))'), true,
      'solo el par completo queda disponible para abrir');

    // Fallo de PDF tras un DOCX guardado: el DOCX queda en la Biblioteca (no hay guardado atómico),
    // pero el par no se marca completo y no se ofrece abrirlo como pareja.
    await execute('window.__documentDraftTest.clearLibrary()');
    await execute('window.__documentDraftTest.failPdf()');
    await execute("[...document.querySelectorAll('button')].find(b=>b.textContent.includes('Exportar revisión a DOCX y PDF')).click()");
    await waitUntil(() => execute('return document.body.textContent.includes("La pareja DOCX/PDF no se ha completado")'));
    assert.deepEqual(await execute('return window.__documentDraftTest.library'), ['/biblioteca/informe.docx'],
      'tras el fallo de PDF la Biblioteca contiene el DOCX y no contiene el PDF');
    assert.equal(await execute('return [...document.querySelectorAll("button")].some(b=>b.textContent.includes("Abrir DOCX") || b.textContent.includes("Abrir PDF"))'), false,
      'el fallo no marca como completada una pareja parcial');
    assert.equal(await execute('return window.__documentDraftTest.exports.length'), 4, 'cada exportación requiere una acción explícita');

    await execute("[...document.querySelectorAll('button')].find(b=>b.textContent.includes('Exportar con plantilla')).click()");
    assert.equal(await execute('return document.querySelector("#report-template-heading")?.textContent.trim()'), 'Elegir plantilla de informe');
    assert.equal(await execute('return document.body.textContent.includes("Documento de prueba · revisión 5")'), true,
      'la vista previa identifica título y revisión actuales');
    await execute("[...document.querySelectorAll('button')].find(b=>b.textContent.trim()==='Cancelar').click()");
    assert.equal(await execute('return window.__documentDraftTest.exports.length'), 4, 'cancelar no genera archivos');
    assert.equal(await execute('return window.__documentDraftTest.library.length'), 1, 'cancelar no deja artefactos nuevos');
    await execute("[...document.querySelectorAll('button')].find(b=>b.textContent.includes('Exportar con plantilla')).click()");
    await execute("const s=document.querySelector('#report-template'); s.value='ejecutivo'; s.dispatchEvent(new Event('change',{bubbles:true}))");
    assert.equal(await execute('return document.body.textContent.includes("Hallazgos")'), true, 'cambiar plantilla actualiza la vista previa');
    await execute("[...document.querySelectorAll('button')].find(b=>b.textContent.trim()==='Exportar DOCX y PDF').click()");
    await waitUntil(() => execute('return window.__documentDraftTest.exports.length === 5'));
    const templated = await execute('return window.__documentDraftTest.exports[4]');
    assert.equal(templated.format, 'TEMPLATE');
    assert.equal(templated.input.revision, 5);
    assert.equal(templated.input.markdown, paired[0].input.markdown, 'plantilla y ambos formatos usan el mismo borrador');
    assert.deepEqual(templated.input.template.sections, ['Resumen ejecutivo', 'Hallazgos', 'Acciones']);
    assert.equal(await execute('return document.body.textContent.includes("guardados con «Resumen ejecutivo»")'), true);

    await execute("document.querySelector('#send-review-button').focus()");
    await key('\uE007');
    await waitUntil(() => execute('return window.__documentDraftTest.calls.length'));
    const actual = await execute('return window.__documentDraftTest.calls');
    assert.equal(actual.length, 1, 'se envía exactamente un mensaje');
    assert.equal(actual[0].channel, 'canal-origen', 'el destino es el canal donde se abrió el documento');
    const payload = JSON.parse(actual[0].text);
    assert.equal(payload.version, 2);
    assert.equal(payload.document_id, 'documento-prueba');
    assert.equal(payload.base_text, 'Intro alfa beta [^1].\n\n[^1]: https://ejemplo.test/fuente\n');
    assert.equal(payload.edited_text, 'Intro alfa beta [^1].\n\n[^1]: https://ejemplo.test/fuente\nAñadida.');
    assert.equal(payload.comments[0].quote, 'beta', 'el envío conserva el fragmento seleccionado con el teclado');

    await execute("document.querySelector('[aria-labelledby=\"document-proposal-heading\"] button').focus()");
    await key('\uE007');
    await waitUntil(() => execute('return document.querySelectorAll(".hunks > li").length === 2'));
    assert.equal(await execute('return document.querySelector("#document-draft-text").value'), payload.edited_text,
      'la respuesta modificada del fake se muestra como propuesta y no pisa el borrador');
    assert.deepEqual(await execute('return [...document.querySelectorAll(".hunks > li")].map(li=>li.textContent.includes("Pendiente"))'),
      [true, true], 'la respuesta fake trae dos cambios pendientes e independientes');
    await execute('document.querySelector(".hunks > li:first-child button").click()');
    await waitUntil(() => execute('return document.querySelector(".hunks > li:first-child")?.textContent.includes("Aceptado")'));
    assert.equal(await execute('return document.querySelector("#document-draft-text").value'),
      payload.edited_text.replace('Intro alfa beta', 'Inicio alfa beta'), 'aceptar el primer cambio actualiza solo ese tramo del borrador');
    await new Promise((resolve) => setTimeout(resolve, 600)); // Entre dos decisiones hace falta medio segundo.
    await execute('document.querySelector(".hunks > li:last-child button:last-child").click()');
    await waitUntil(() => execute('return document.querySelector(".hunks > li:last-child")?.textContent.includes("Rechazado")'));
    const finalDraft = payload.edited_text.replace('Intro alfa beta', 'Inicio alfa beta');
    assert.equal(await execute('return document.querySelector("#document-draft-text").value'), finalDraft,
      'el cambio rechazado no se aplica al borrador final');
    const saved = await execute('return JSON.parse(localStorage.getItem("omabot.document-draft.v1:canal-origen:documento-prueba"))');
    assert.deepEqual(saved.history.slice(-2).map((version: any) => version.label),
      ['Antes de aceptar el cambio 1', 'Antes de rechazar el cambio 2'], 'el historial registra ambas transiciones');
    assert.deepEqual(saved.history.slice(-2).map((version: any) => version.markdown),
      [payload.edited_text, finalDraft], 'el historial conserva el borrador previo a cada transición');
    assert.equal(saved.markdown, finalDraft);
    assert.equal(await execute('return document.querySelector(".hunks > li:last-child")?.textContent.includes("Rechazado")'), true);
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
