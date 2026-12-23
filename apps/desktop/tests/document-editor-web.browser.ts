// Editor de textos de punta a punta en la versión web (#1248), solo con teclado.
// Compila e2e/document-editor-web.html en modo `web` (el de `npm run build:web`), lo sirve con
// `vite preview` y lo maneja con WebDriver: abrir la página, comentar dos fragmentos, editar un
// párrafo, enviar, traer la propuesta del puente falso, aceptarla en parte y volver atrás.
// Ninguna acción usa el ratón ni `click()`: Tab, Mayús+Tab, flechas, Inicio/Fin e Intro.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { createServer as createNetServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { build, preview } from 'vite';

const desktop = resolve(fileURLToPath(new URL('..', import.meta.url)));
const configFile = resolve(desktop, 'e2e/document-editor-web.vite.config.ts');

const KEY = {
  tab: '', enter: '', shift: '', control: '',
  end: '', home: '', down: '',
};

test('Editor de textos web: abrir, comentar, editar, enviar, aceptar en parte y volver atrás con teclado', { timeout: 180_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }

  // Carpeta corta en /tmp: con rutas largas Chromium no puede crear su socket.
  const outDir = mkdtempSync(join(tmpdir(), 'ob-web-'));
  let server: Awaited<ReturnType<typeof preview>> | undefined;
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  try {
    await build({ configFile, mode: 'web', logLevel: 'warn', build: { outDir, emptyOutDir: true } });
    const appPort = await freePort();
    try {
      server = await preview({
        configFile, mode: 'web', logLevel: 'warn',
        build: { outDir },
        preview: { host: '127.0.0.1', port: appPort, strictPort: true, open: false },
      });
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') {
        t.skip('El entorno bloquea el puerto local que necesita la prueba de navegador');
        return;
      }
      throw error;
    }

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
        args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1280,900'],
      } } },
    });
    session = created.sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const execute = (script: string) => command('POST', '/execute/sync', { script, args: [] });

    // Teclado: cada tecla es un keyDown/keyUp real; los modificadores se mantienen mientras dura el grupo.
    const press = (...keys: string[]) => command('POST', '/actions', {
      actions: [{ type: 'key', id: 'keyboard', actions: keys.flatMap((value) => [
        { type: 'keyDown', value }, { type: 'keyUp', value },
      ]) }],
    });
    const chord = (modifier: string, ...keys: string[]) => command('POST', '/actions', {
      actions: [{ type: 'key', id: 'keyboard', actions: [
        { type: 'keyDown', value: modifier },
        ...keys.flatMap((value) => [{ type: 'keyDown', value }, { type: 'keyUp', value }]),
        { type: 'keyUp', value: modifier },
      ] }],
    });
    const type = (text: string) => press(...[...text]);
    const activeMatches = (predicate: string) => execute(`const el = document.activeElement; return !!(${predicate});`);
    /** Pulsa Tab (o Mayús+Tab) hasta que el foco cumple `predicate`; falla si no se alcanza. */
    const tabTo = async (predicate: string, what: string, back = false) => {
      for (let i = 0; i < 60; i += 1) {
        if (await activeMatches(predicate)) return;
        if (back) await chord(KEY.shift, KEY.tab);
        else await press(KEY.tab);
      }
      throw new Error(`No se llega con ${back ? 'Mayús+Tab' : 'Tab'} a ${what}`);
    };
    const buttonNamed = (label: string, describedBy?: string) => {
      const described = describedBy === undefined ? 'true'
        : `document.getElementById(el.getAttribute('aria-describedby') ?? '')?.textContent.trim().startsWith(${JSON.stringify(describedBy)})`;
      return `el.tagName === 'BUTTON' && el.textContent.trim() === ${JSON.stringify(label)} && ${described}`;
    };
    const draftText = () => execute('return document.querySelector("#document-draft-text").value');
    const selectedText = () => execute(`const el = document.querySelector('#document-draft-text');
      return el.value.slice(el.selectionStart, el.selectionEnd);`);
    const noOverflow = () => execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth');

    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/document-editor-web.html` });
    await waitUntil(() => execute('return [...document.querySelectorAll("button")].some(b => b.textContent.includes("Informe trimestral"))'));
    const original: string = await execute('return window.__documentEditorWeb.original');

    // 1. Abrir el documento desde la lista de páginas del canal.
    await tabTo(`el.tagName === 'BUTTON' && el.textContent.includes('Informe trimestral')`, 'la página «Informe trimestral»');
    await press(KEY.enter);
    await waitUntil(() => activeMatches(`el.tagName === 'H3' && el.textContent.trim() === 'Informe trimestral'`));
    await tabTo(buttonNamed('Revisar'), 'el botón «Revisar»', true);
    await press(KEY.enter);
    await waitUntil(() => activeMatches(`el.id === 'document-draft-heading'`));
    assert.equal(await draftText(), original, 'el editor abre el texto que devuelve el puente');

    // 2. Comentar dos fragmentos: cada uno se selecciona con Mayús+Fin en el textarea.
    const comment = async (line: number, quote: string, note: string, count: number) => {
      await tabTo(`el.id === 'document-draft-text'`, 'el texto del borrador', true);
      await chord(KEY.control, KEY.home);
      await press(...Array.from({ length: line }, () => KEY.down), KEY.home);
      await chord(KEY.shift, KEY.end);
      assert.equal(await selectedText(), quote, `la selección «${quote}» se hace con el teclado`);
      await press(KEY.tab);
      assert.equal(await execute('return document.activeElement.id'), 'document-draft-note', 'Tab lleva del texto a la nota');
      await type(note);
      await press(KEY.tab);
      assert.equal(await activeMatches(buttonNamed('Comentar selección')), true, 'Tab lleva de la nota a «Comentar selección»');
      await press(KEY.enter);
      await waitUntil(() => execute(`return document.querySelectorAll('.comments > li').length === ${count}`));
    };
    await tabTo(`el.id === 'document-draft-text'`, 'el texto del borrador');
    await comment(2, 'Las ventas subieron en marzo.', 'Falta la cifra exacta', 1);
    await comment(6, 'Queda pendiente la auditoría.', 'Indicar la fecha', 2);
    assert.deepEqual(await execute('return [...document.querySelectorAll(".comments blockquote")].map(q => q.textContent)'),
      ['Las ventas subieron en marzo.', 'Queda pendiente la auditoría.'], 'los dos comentarios quedan anclados a su fragmento');

    // 3. Editar un párrafo: al final de «El equipo cerró…» se añade una frase.
    await tabTo(`el.id === 'document-draft-text'`, 'el texto del borrador', true);
    await chord(KEY.control, KEY.home);
    await press(KEY.down, KEY.down, KEY.down, KEY.down, KEY.end);
    await type(' Dos llegaron antes de plazo.');
    const edited = original.replace('El equipo cerró tres proyectos.', 'El equipo cerró tres proyectos. Dos llegaron antes de plazo.');
    assert.equal(await draftText(), edited, 'la edición cambia solo ese párrafo');
    assert.equal(await execute('return window.__documentEditorWeb.sends.length'), 0, 'comentar y editar no envían nada');

    // 4. Enviar los cambios al chat: un único mensaje estructurado al canal del documento.
    await tabTo(`el.id === 'send-review-button'`, '«Enviar cambios al chat»');
    await press(KEY.enter);
    await waitUntil(() => execute('return window.__documentEditorWeb.sends.length === 1'));
    await waitUntil(() => execute('return document.body.textContent.includes("Revisión enviada al chat del canal.")'));
    const [sent] = await execute('return window.__documentEditorWeb.sends');
    assert.equal(sent.channel, 'canal-web');
    const payload = JSON.parse(sent.text);
    assert.equal(payload.format, 'omabot.document-review');
    assert.equal(payload.document_id, 'informe-trimestral');
    assert.equal(payload.base_text, original);
    assert.equal(payload.edited_text, edited);
    assert.deepEqual(payload.comments.map((c: { quote: string; note: string }) => [c.quote, c.note]), [
      ['Las ventas subieron en marzo.', 'Falta la cifra exacta'],
      ['Queda pendiente la auditoría.', 'Indicar la fecha'],
    ], 'el mensaje lleva los dos comentarios con su texto');

    // 5. Traer la propuesta del bot fake: el foco pasa a la propuesta con dos cambios pendientes.
    await tabTo(buttonNamed('Traer la respuesta del bot a esta revisión'), '«Traer la respuesta del bot»');
    await press(KEY.enter);
    await waitUntil(() => activeMatches(`el.id === 'document-proposal-heading'`));
    assert.deepEqual(await execute('return [...document.querySelectorAll(".hunks > li .meta:first-child")].map(p => p.textContent.trim())'),
      ['Cambio 1: Pendiente', 'Cambio 2: Pendiente'], 'la propuesta se ve como dos cambios marcados');
    assert.equal(await draftText(), edited, 'la propuesta no pisa el borrador hasta aceptarla');

    // 6. Aceptar en parte: el cambio 1 sí, el 2 no.
    await tabTo(buttonNamed('Aceptar', 'Cambio 1'), '«Aceptar» del cambio 1');
    await press(KEY.enter);
    await waitUntil(() => activeMatches(`el.id === 'hunk-status-1' && el.textContent.includes('Aceptado')`));
    const accepted = edited.replace('Las ventas subieron en marzo.', 'Las ventas subieron un 12 % en marzo.');
    assert.equal(await draftText(), accepted, 'aceptar el cambio 1 solo cambia su párrafo');
    await tabTo(buttonNamed('Rechazar', 'Cambio 2'), '«Rechazar» del cambio 2');
    await new Promise((resolve) => setTimeout(resolve, 600)); // Entre dos decisiones hace falta medio segundo.
    await press(KEY.enter);
    await waitUntil(() => activeMatches(`el.id === 'hunk-status-2' && el.textContent.includes('Rechazado')`));
    assert.equal(await draftText(), accepted, 'el cambio rechazado no se aplica');

    // 7. Volver atrás: a la versión de antes de aceptar el cambio 1.
    await tabTo(buttonNamed('Volver a esta versión', 'Antes de aceptar el cambio 1'), '«Volver a esta versión» de antes de aceptar');
    await press(KEY.enter);
    await waitUntil(() => activeMatches(`el.id === 'document-history-heading'`));
    assert.equal(await draftText(), edited, 'volver atrás recupera el borrador enviado');
    assert.deepEqual(await execute('return [...document.querySelectorAll(".hunks > li .meta:first-child")].map(p => p.textContent.trim())'),
      ['Cambio 1: Pendiente', 'Cambio 2: Pendiente'], 'los dos cambios vuelven a estar pendientes');
    assert.equal(await execute('return document.body.textContent.includes("Has vuelto a «Antes de aceptar el cambio 1»")'), true);
    assert.equal(await execute('return document.querySelectorAll(".comments > li").length'), 2, 'los comentarios siguen ahí');

    // Nada sale del equipo: solo el puente local y los recursos del propio servidor.
    assert.equal(await execute('return window.__documentEditorWeb.sends.length'), 1, 'se ha enviado un único mensaje');
    const commands: string[] = await execute('return window.__documentEditorWeb.commands');
    assert.deepEqual([...new Set(commands)].sort(),
      ['request:get_channel_page', 'request:list_channel_pages', 'request:list_messages', 'send_message'],
      'el editor solo usa el puente para listar, abrir, enviar y leer la respuesta');
    assert.equal(await execute(`return performance.getEntriesByType('resource')
      .every(entry => new URL(entry.name).origin === location.origin)`), true, 'la página no pide nada a otros orígenes');
    assert.equal(await noOverflow(), true, 'la vista web no desborda horizontalmente');
  } finally {
    if (session && driver?.exitCode === null) {
      try {
        const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7);
        if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' });
      } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await server?.close();
    rmSync(outDir, { recursive: true, force: true });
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
