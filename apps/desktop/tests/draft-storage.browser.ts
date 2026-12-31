// Guardado de borradores en un navegador real: qué pasa cuando no cabe, cuando la página cambia de
// versión y cuando el mismo borrador está abierto en dos ventanas. Nunca se pierde lo escrito en
// silencio. Usa la revisión de documentos; la hoja y la presentación comparten el guardado.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { writeFile } from 'node:fs/promises';
import { createServer as createNetServer, type AddressInfo } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const KEY = 'omabot.document-draft.v1:canal-origen:documento-prueba';

test('Borradores: sin sitio, con versión nueva de la página y en dos ventanas', { timeout: 175_000 }, async (t) => {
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
  let session = '';
  let driverPort = 0;
  try {
    try {
      await vite.listen();
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
      t.skip('El entorno bloquea el puerto local que necesita la prueba de navegador');
      return;
    }
    const appPort = (vite.httpServer?.address() as AddressInfo).port;
    driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    const until = async (check: () => Promise<unknown>, what: string) => {
      const deadline = Date.now() + 15_000;
      while (Date.now() < deadline) {
        if (await check().catch(() => false)) return;
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
      throw new Error(`Tiempo agotado: ${what}`);
    };
    await until(async () => (await wd('GET', '/status')).ready, 'chromedriver');
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
      args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars', '--window-size=1100,900'],
    } } } })).sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const run = <T = any>(script: string, ...args: unknown[]): Promise<T> => command('POST', '/execute/sync', { script, args });
    const open = async (query = '') => {
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/document-draft.html?${query}` });
      await until(() => run(`return document.querySelector('#document-draft-text')`), 'editor');
    };
    const write = (text: string) => run(`const e = document.querySelector('#document-draft-text'); e.value = arguments[0]; e.dispatchEvent(new Event('input', { bubbles: true }));`, text);
    const value = () => run<string>(`return document.querySelector('#document-draft-text').value`);
    const says = (text: string) => until(() => run(`return document.body.textContent.includes(arguments[0])`, text), `«${text}»`);
    const click = (label: string) => until(() => run(`const b = [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === arguments[0] && !b.disabled); b?.click(); return !!b;`, label), label);
    const labels = () => run<string[]>(`return [...document.querySelectorAll('.versions strong')].map((el) => el.textContent)`);

    await t.test('sin sitio: suelta historial, lo dice, y si no cabe ni el texto queda un aviso fijo', async () => {
      await open();
      const long = (n: number) => `Texto ${n}. ${'a'.repeat(230_000)}`;
      for (let n = 0; n < 24; n++) {
        await write(long(n));
        await click('Guardar versión');
      }
      await says('versiones antiguas del historial');
      const seen = await labels();
      assert.ok(seen.length < 24 && seen.at(-1) === 'Versión 5 de la página', `queda la primera y las últimas: ${seen.length}`);
      await open();
      assert.equal(await value(), long(23), 'al recargar está lo último escrito');
      assert.deepEqual(await labels(), seen, 'y el mismo historial que se veía');
      // Otra cosa ocupa todo lo demás: ya no cabe nada más largo.
      await run(`localStorage.removeItem(arguments[0]); let size = 1 << 21; for (let i = 0; size > 16; i++) { try { localStorage.setItem('relleno' + i, 'r'.repeat(size)); } catch { size >>= 1; } }`, KEY);
      await write(long(24) + 'b'.repeat(400_000));
      await says('Este borrador no se está guardando.');
      await click('Guardar versión');
      await says('no se ha podido guardar en este equipo');
      await run('localStorage.clear()');
      await write('corto');
      await until(() => run(`return !document.body.textContent.includes('Este borrador no se está guardando.')`), 'se quita al poder guardar');
      await open();
      assert.equal(await value(), 'corto');
    });

    await t.test('versión nueva de la página: el borrador de la anterior se ofrece, no se borra', async () => {
      await run('localStorage.clear()');
      await open('version=5');
      await write('Lo mío sobre la cinco');
      await click('Guardar versión');
      await open('version=6&texto=Publicado%20seis');
      await says('Tienes un borrador sobre la versión 5.');
      assert.equal(await value(), 'Publicado seis');
      await write('Algo sobre la seis');
      await click('Seguir con mi borrador');
      assert.equal(await value(), 'Lo mío sobre la cinco');
      await says('Estás con tu borrador sobre la versión 5');
      await write('Lo mío, seguido');
      await click('Ver la versión nueva');
      assert.equal(await value(), 'Algo sobre la seis', 'cada uno guarda lo suyo');
      await open('version=6&texto=Publicado%20seis');
      assert.equal(await value(), 'Algo sobre la seis');
      await click('Ver la versión nueva');
      await until(() => run(`return !document.body.textContent.includes('Tienes un borrador')`), 'aviso recogido');
      await open('version=6&texto=Publicado%20seis');
      await click('Seguir con mi borrador');
      assert.equal(await value(), 'Lo mío, seguido', 'mirar la nueva no lo descarta');
      await open('version=6&texto=Publicado%20seis');
      await click('Descartar mi borrador');
      assert.ok(await run(`return localStorage.getItem(arguments[0]) !== null`, KEY), 'descartar pide confirmarlo');
      await click('Sí, descartarlo del todo');
      await until(() => run(`return localStorage.getItem(arguments[0]) === null`, KEY), 'descartado');
      await open('version=6&texto=Publicado%20seis');
      assert.equal(await run(`return document.body.textContent.includes('Tienes un borrador')`), false);
    });

    await t.test('dos ventanas: la que no tiene nada pendiente se pone al día; la que sí, elige', async () => {
      await run('localStorage.clear()');
      await open();
      const first = await command('GET', '/window');
      const { handle: second } = await command('POST', '/window/new', { type: 'tab' });
      const go = (handle: string) => command('POST', '/window', { handle });
      await go(second);
      await open();
      await write('Escrito en la segunda');
      await go(first);
      await says('Se ha puesto al día con lo que has guardado en otra ventana.');
      assert.equal(await value(), 'Escrito en la segunda');
      await go(second);
      await command('DELETE', '/window');
      await go(first);
      // Las dos escriben a la vez: aquí aún no ha llegado el aviso de lo que la otra acaba de guardar.
      await run(`const [key, text] = arguments; const other = { ...JSON.parse(localStorage.getItem(key + ':actual')), markdown: text, saved: 99 };
        localStorage.setItem(key + ':actual', JSON.stringify(other)); localStorage.setItem(key + ':marca', '99-otra');`, KEY, 'La segunda sigue');
      await write('La primera también');
      await says('Este borrador ha cambiado en otra ventana.');
      assert.equal(await value(), 'La primera también', 'lo escrito sigue a la vista');
      assert.equal(JSON.parse(await run(`return localStorage.getItem(arguments[0] + ':actual')`, KEY)).markdown, 'La segunda sigue', 'y lo de la otra no se ha tocado');
      await click('Quedarme con este');
      await until(async () => (await labels())[0] === 'Lo que había en la otra ventana', 'la otra, al historial');
      await open();
      assert.equal(await value(), 'La primera también');
      assert.ok((await labels()).includes('Lo que había en la otra ventana'));
      await run(`const versions = [...document.querySelectorAll('.versions li')]; versions.find((li) => li.textContent.includes('Lo que había en la otra ventana')).querySelector('button').click()`);
      await until(async () => await value() === 'La segunda sigue', 'y se puede recuperar');
    });

    await t.test('la hoja: borrador de otra versión, dos ventanas y sin sitio', async () => {
      const sheet = async (query: string) => {
        await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/spreadsheet-draft.html?${query}` });
        await until(() => run(`return document.querySelector('#cell-1-1')`), 'hoja');
      };
      const cell = () => run<string>(`return document.querySelector('#cell-1-1').value`);
      const put = (text: string) => run(`const e = document.querySelector('#cell-1-1'); e.value = arguments[0]; e.dispatchEvent(new Event('input', { bubbles: true }));`, text);
      const key = 'omabot.spreadsheet-draft.v1:canal-hoja-fake:hoja-prueba';
      await run('localStorage.clear()');
      await sheet('version=3');
      await put('12');
      const next = 'version=4&hoja=Concepto,Coste%0AServicio,99';
      await sheet(next);
      await says('Tienes un borrador sobre la versión 3.');
      assert.equal(await cell(), '99');
      await click('Seguir con mi borrador');
      assert.equal(await cell(), '12', 'el borrador de la hoja anterior sigue entero');
      await click('Ver la versión nueva');
      assert.equal(await cell(), '99');
      await put('100');
      await run(`const [key] = arguments; const other = { ...JSON.parse(localStorage.getItem(key + ':actual')), saved: 99 }; other.rows[1][1] = '55';
        localStorage.setItem(key + ':actual', JSON.stringify(other)); localStorage.setItem(key + ':marca', '99-otra');`, `${key}:v4`);
      await put('101');
      await says('Este borrador ha cambiado en otra ventana.');
      await click('Usar el de la otra ventana');
      assert.equal(await cell(), '55');
      await says('Lo que había en esta ventana');
      await run(`localStorage.clear(); let size = 1 << 21; for (let i = 0; size > 0; i++) { try { localStorage.setItem('relleno' + i, 'r'.repeat(size)); } catch { size >>= 1; } }`);
      await put('102');
      await says('Este borrador no se está guardando.');
      await run('localStorage.clear()');
    });

    await t.test('la presentación: dos ventanas y sin sitio', async () => {
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/presentation-draft.html` });
      await until(() => run(`return document.querySelector('article input')`), 'presentación');
      const title = () => run<string>(`return document.querySelector('article input').value`);
      const put = (text: string) => run(`const e = document.querySelector('article input'); e.value = arguments[0]; e.dispatchEvent(new Event('input', { bubbles: true }));`, text);
      const key = 'omabot.presentation-draft.canal-presentacion-fake';
      await put('Uno');
      await run(`const [key] = arguments; const other = JSON.parse(localStorage.getItem(key)); other.slides[0].title = 'De la otra'; localStorage.setItem(key, JSON.stringify(other)); localStorage.setItem(key + ':marca', '99-otra');`, key);
      await put('Dos');
      await says('Este borrador ha cambiado en otra ventana.');
      assert.equal(JSON.parse(await run(`return localStorage.getItem(arguments[0])`, key)).slides[0].title, 'De la otra', 'no se ha escrito encima');
      await click('Usar el de la otra ventana');
      assert.equal(await title(), 'De la otra');
      await run(`localStorage.clear(); let size = 1 << 21; for (let i = 0; size > 0; i++) { try { localStorage.setItem('relleno' + i, 'r'.repeat(size)); } catch { size >>= 1; } }`);
      await put('Tres');
      await says('Este borrador no se está guardando.');
      await run('localStorage.clear()');
    });

    // Lo mismo en los tres editores. `text` y `put` leen y escriben un campo del borrador.
    const editors = [
      { name: 'documento', url: 'document-draft.html?version=5', key: KEY, field: '#document-draft-text', close: 'Cerrar revisión', core: true, set: 'd.markdown = v', history: true },
      { name: 'hoja', url: 'spreadsheet-draft.html?version=3', key: 'omabot.spreadsheet-draft.v1:canal-hoja-fake:hoja-prueba', field: '#cell-1-1', close: 'Cerrar revisión', core: true, set: 'd.rows[1][1] = v', history: true },
      { name: 'presentación', url: 'presentation-draft.html?', key: 'omabot.presentation-draft.canal-presentacion-fake', field: 'article input', close: 'Cerrar', core: false, set: 'd.slides[0].title = v', history: false },
    ];
    const FILL = `let size = 1 << 21; for (let i = 0; size > 0; i++) { try { localStorage.setItem('relleno' + i, 'r'.repeat(size)); } catch { size >>= 1; } }`;
    const FREE = `Object.keys(localStorage).filter((k) => k.startsWith('relleno')).forEach((k) => localStorage.removeItem(k));`;
    const PUT = `const e = document.querySelector(arguments[0]); e.value = arguments[1]; e.dispatchEvent(new Event('input', { bubbles: true }));`;
    for (const editor of editors) {
      const show = async (extra = '') => {
        await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/${editor.url}${extra}` });
        await until(() => run(`return document.querySelector(arguments[0])`, editor.field), editor.name);
      };
      const text = () => run<string>(`return document.querySelector(arguments[0]).value`, editor.field);
      const put = (value: string) => run(PUT, editor.field, value);
      const saved = () => run<string>(`return localStorage.getItem(arguments[0]) ?? ''`, editor.key + (editor.core ? ':actual' : ''));
      const silent = (words: string) => until(() => run(`return !document.body.textContent.includes(arguments[0])`, words), `sin «${words}»`);

      await t.test(`${editor.name}: lo que no cupo no lo tapa otra ventana, y se guarda en cuanto hay sitio`, async () => {
        await run('localStorage.clear()');
        await show();
        const first = await command('GET', '/window');
        const { handle: second } = await command('POST', '/window/new', { type: 'tab' });
        const go = (handle: string) => command('POST', '/window', { handle });
        await go(second);
        await show();
        // Cada pestaña puede ser otro proceso: lo que guarda una tarda un poco en verse en la otra.
        const full = () => until(() => run(`return Object.keys(localStorage).some((k) => k.startsWith('relleno'))`), 'lleno');
        await go(first);
        await run(FILL);
        await put('De la primera');
        await says('Este borrador no se está guardando.');
        // La segunda hace sitio y guarda lo suyo.
        await go(second);
        await full();
        await run(FREE + PUT, editor.field, 'De la segunda');
        await until(async () => (await saved()).includes('De la segunda'), 'guarda la segunda');
        await go(first);
        await says('Este borrador ha cambiado en otra ventana.');
        assert.equal(await text(), 'De la primera', 'lo de la primera sigue a la vista');
        await click('Quedarme con este');
        await until(async () => (await saved()).includes('De la primera'), 'guardado al elegir');
        if (editor.history) await says('Lo que había en la otra ventana');
        // Y si la otra solo hace sitio, se guarda sin tocar nada.
        await run(FILL);
        await put('De la primera, más largo que antes para que no quepa en su sitio. '.repeat(20).trim());
        await says('Este borrador no se está guardando.');
        await go(second);
        await full();
        await run(FREE);
        await command('DELETE', '/window');
        await go(first);
        await silent('Este borrador no se está guardando.');
        assert.ok((await saved()).includes('más largo que antes'), 'guardado solo');
      });

      await t.test(`${editor.name}: cerrar con algo sin guardar avisa, y al volver sigue ahí`, async () => {
        await run('localStorage.clear()');
        await show();
        await run(FILL);
        await put('Sin sitio');
        await says('Este borrador no se está guardando.');
        await click(editor.close);
        await says('No se ha cerrado');
        assert.equal(await text(), 'Sin sitio');
        await click('Cerrar igualmente');
        await click('Volver a abrir');
        await until(async () => await text() === 'Sin sitio', 'lo escrito se recupera');
        await says('Este borrador no se está guardando.');
        await run(FREE);
        await run(`window.dispatchEvent(new Event('focus'))`);
        await silent('Este borrador no se está guardando.');
        assert.ok((await saved()).includes('Sin sitio'));
        await click(editor.close);
        await click('Volver a abrir');
        assert.equal(await text(), 'Sin sitio');
      });

      await t.test(`${editor.name}: si otra ventana lo borra, se dice y se puede volver a guardar`, async () => {
        await run('localStorage.clear()');
        await show();
        await put('Lo mío');
        await until(async () => (await saved()).includes('Lo mío'), 'guardado');
        const first = await command('GET', '/window');
        const { handle: second } = await command('POST', '/window/new', { type: 'tab' });
        await command('POST', '/window', { handle: second });
        await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/${editor.url}` });
        await run('localStorage.clear()');
        await command('DELETE', '/window');
        await command('POST', '/window', { handle: first });
        await says('Este borrador se ha borrado desde otra ventana.');
        assert.equal(await text(), 'Lo mío');
        await click('Volver a guardarlo');
        await until(async () => (await saved()).includes('Lo mío'), 'guardado otra vez');
      });

      await t.test(`${editor.name}: lo escrito con una versión anterior de la aplicación no se pierde`, async () => {
        await run('localStorage.clear()');
        await show();
        await put('uno');
        await put('Con la nueva');
        await until(async () => (await saved()).includes('Con la nueva'), 'guardado');
        // La versión anterior solo lee y escribe la clave principal.
        await run(`const [key, v] = arguments; const d = JSON.parse(localStorage.getItem(key)); ${editor.set}; localStorage.setItem(key, JSON.stringify(d));`, editor.key, 'Con la anterior');
        await show();
        if (editor.history) {
          await says('Hay dos copias distintas de este borrador.');
          assert.equal(await text(), 'Con la nueva');
          await click('Usar la otra copia');
          await says('Lo que había en esta copia');
        }
        await until(async () => await text() === 'Con la anterior', 'lo escrito con la anterior');
        await show();
        assert.equal(await text(), 'Con la anterior');
        assert.equal(await run(`return document.body.textContent.includes('Hay dos copias')`), false, 'resuelto');
      });

      await t.test(`${editor.name}: lo que no se puede leer se aparta, no se pisa`, async () => {
        const sharedPrefix = 'cabecera'.repeat(20);
        const literal = `${sharedPrefix} final A`;
        const twin = `${sharedPrefix} final B <img data-aside-test="tag" src=x> & \"literal\"`;
        await run(`localStorage.clear(); localStorage.setItem(arguments[0], '{roto'); localStorage.setItem(arguments[0] + ':v4:ilegible', arguments[1]); localStorage.setItem(arguments[0] + ':v3:ilegible', arguments[2]);`, editor.key, literal, twin);
        await show();
        await says('que no se puede leer');
        assert.deepEqual(await run(`return [...document.querySelectorAll('[data-aside-row]')].map((row) => row.querySelector('.aside-preview')?.textContent)`, literal), [literal.slice(0, 120), literal.slice(0, 120)], 'dos textos con el mismo prefijo se ven iguales hasta inspeccionarlos');
        assert.deepEqual(await run(`return [...document.querySelectorAll('[data-aside-row]')].map((row) => row.querySelector('pre')?.textContent)`, literal), [twin, literal], 'se puede inspeccionar completo cada texto antes de actuar');
        assert.equal(await run(`return document.querySelector('[data-aside-row] pre')?.querySelectorAll('*').length`), 0, 'las etiquetas HTML se muestran como texto y no se crean nodos');
        await put('Nuevo');
        await until(async () => (await saved()).includes('Nuevo'), 'guardado');
        assert.equal(await run(`return localStorage.getItem(arguments[0] + ':ilegible')`, editor.key), '{roto');
        await until(() => run(`return document.querySelectorAll('[data-aside-row]').length === 3`), 'los tres textos apartados');
        // El portapapeles inaccesible deja el texto literal disponible para copiarlo a mano.
        const stub = (fails: boolean) => run(`Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { if (${fails}) throw new Error('no'); window.__copied = text; } } });`);
        await stub(true);
        await click('Copiar el texto');
        await until(() => run(`return document.querySelector('textarea[aria-label="Texto apartado"]')?.value === '{roto'`), 'copia a mano');
        await stub(false);
        await run(`const row = [...document.querySelectorAll('[data-aside-row]')].find((item) => item.querySelector('pre')?.textContent === arguments[0]); row.querySelector('button').click();`, literal);
        await until(() => run(`return window.__copied === arguments[0]`, literal), 'copia literal, sin interpretar markup');

        // Si otra ventana cambia la entrada después de mostrarla, no copia la instantánea equivocada.
        const replacement = `${sharedPrefix} texto sustituido`;
        await run(`window.__copied = ''; localStorage.setItem(arguments[0], arguments[1]);`, `${editor.key}:v4:ilegible`, replacement);
        await run(`const row = [...document.querySelectorAll('[data-aside-row]')].find((item) => item.querySelector('pre')?.textContent === arguments[0]); row.querySelector('button').click();`, literal);
        await says('cambió en otra ventana');
        assert.equal(await run(`return window.__copied`), '', 'no copia contenido distinto del que se identificaba');
        await until(() => run(`return [...document.querySelectorAll('[data-aside-row] pre')].some((pre) => pre.textContent === arguments[0])`, replacement), 'vista actualizada');
        await run(`const row = [...document.querySelectorAll('[data-aside-row]')].find((item) => item.querySelector('pre')?.textContent === arguments[0]); row.querySelector('button').click();`, replacement);
        await until(() => run(`return window.__copied === arguments[0]`, replacement), 'copia el contenido después de revisar la vista actualizada');

        // Un fallo de lectura es distinto de una entrada borrada y ofrece reintento.
        await run(`window.__copied = ''; window.__asideFailKey = arguments[0]; window.__asideGetItem = Storage.prototype.getItem; Storage.prototype.getItem = function (key) { if (key === window.__asideFailKey) throw new Error('inaccesible'); return window.__asideGetItem.call(this, key); };`, `${editor.key}:v3:ilegible`);
        await run(`const row = [...document.querySelectorAll('[data-aside-row]')].find((item) => item.querySelector('pre')?.textContent === arguments[0]); row.querySelector('button').click();`, twin);
        await says('No se pudo leer este texto apartado');
        await run(`Storage.prototype.getItem = window.__asideGetItem;`);
        await click('Reintentar lectura');
        await says('Ya se puede leer. Revísalo antes de copiarlo o descartarlo.');
        assert.equal(await run(`return window.__copied`), '', 'reintentar lectura no copia');
        await run(`const row = [...document.querySelectorAll('[data-aside-row]')].find((item) => item.querySelector('pre')?.textContent === arguments[0]); row.querySelector('button').click();`, twin);
        await until(() => run(`return window.__copied === arguments[0]`, twin), 'copia tras revisar el contenido recuperado');

        const corruptRow = `const row = [...document.querySelectorAll('[data-aside-row]')].find((item) => item.textContent.includes('{roto'));`;
        await run(`${corruptRow} row.querySelector('[data-ask]').click();`);
        await until(() => run(`return document.activeElement.getAttribute('data-keep') === arguments[0]`, editor.key + ':ilegible'), 'el foco va a conservar');
        await run(`${corruptRow} row.querySelector('[data-keep]').click();`);
        await until(() => run(`return document.activeElement.getAttribute('data-ask') === arguments[0]`, editor.key + ':ilegible'), 'al cancelar el foco vuelve a descartar');
        assert.equal(await run(`return localStorage.getItem(arguments[0] + ':ilegible')`, editor.key), '{roto', 'sin confirmar no se borra');
        if (process.env.OMABOT_SHOT) await writeFile(`${process.env.OMABOT_SHOT}-${editor.name}.png`, Buffer.from(await command('GET', '/screenshot'), 'base64'));
        await run(`${corruptRow} row.querySelector('[data-ask]').click();`);
        await click('Sí, descartar');
        await says('Descartado.');
        assert.equal(await run(`return localStorage.getItem(arguments[0] + ':ilegible')`, editor.key), null);
        assert.equal(await run(`return localStorage.getItem(arguments[0])`, `${editor.key}:v4:ilegible`), replacement, 'solo se borra el apartado elegido');
        assert.equal(await run(`return localStorage.getItem(arguments[0])`, `${editor.key}:v3:ilegible`), twin, 'el otro texto parecido se conserva');
        assert.equal(await text(), 'Nuevo', 'el borrador sigue igual');
      });

      await t.test(`${editor.name}: no confirma ni borra textos apartados mientras el almacenamiento no se lee`, async () => {
        const firstText = '<b>primero & literal</b>';
        const secondText = 'segundo <img src=x> & literal';
        const firstKey = `${editor.key}:ilegible`;
        const secondKey = `${editor.key}:ilegible-2`;
        await run(`localStorage.clear(); localStorage.setItem(arguments[0], arguments[2]); localStorage.setItem(arguments[1], arguments[3]);`, firstKey, secondKey, firstText, secondText);
        await show();
        // La página se acaba de cargar: el portapapeles simulado se pone ahora.
        await run(`window.__copied = ''; Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text) => { window.__copied = text; } } });`);
        await run(`window.__asideFailKeys = new Set(arguments); window.__asideGetItem = Storage.prototype.getItem; Storage.prototype.getItem = function (key) { if (window.__asideFailKeys.has(key)) throw new Error('inaccesible'); return window.__asideGetItem.call(this, key); };`, firstKey, secondKey);
        try {
          await click('Copiar el texto');
          await says('No se pudo leer este texto apartado');
          assert.equal(await run(`return document.querySelectorAll('[data-ask]').length`), 0, 'no se ofrece confirmar el descarte de una entrada ilegible');
          assert.equal(await run(`return [...document.querySelectorAll('button')].some((button) => button.textContent.trim() === 'Sí, descartar')`), false);
          assert.deepEqual(await run(`return [window.__asideGetItem.call(localStorage, arguments[0]), window.__asideGetItem.call(localStorage, arguments[1])]`, firstKey, secondKey), [firstText, secondText], 'no se borra mientras no se puede revisar');
        } finally {
          await run(`Storage.prototype.getItem = window.__asideGetItem;`);
        }
        await click('Reintentar lectura');
        await says('Ya se puede leer. Revísalo antes de copiarlo o descartarlo.');
        assert.equal(await run(`return window.__copied`), '', 'restaurar el almacenamiento solo vuelve a mostrar los textos');
        assert.deepEqual(await run(`return [...document.querySelectorAll('[data-aside-row] pre')].map((pre) => pre.textContent)`), [firstText, secondText]);
        await run(`const row = [...document.querySelectorAll('[data-aside-row]')].find((item) => item.querySelector('pre')?.textContent === arguments[0]); row.querySelector('[data-ask]').click();`, firstText);
        await until(() => run(`return [...document.querySelectorAll('[data-aside-row]')].some((row) => row.querySelector('details[open] pre')?.textContent === arguments[0])`, firstText), 'la confirmación enseña el texto completo');
        assert.deepEqual(await run(`return [...document.querySelectorAll('[data-aside-row] pre')].map((pre) => pre.textContent)`), [firstText, secondText], 'los dos textos vistos siguen disponibles hasta confirmar');
        await click('Sí, descartar');
        assert.deepEqual(await run(`return [localStorage.getItem(arguments[0]), localStorage.getItem(arguments[1])]`, firstKey, secondKey), [null, secondText], 'solo se borra el texto inspeccionado y elegido');
      });

      if (!editor.history) continue;
      const at = (version: number, value: string) => editor.name === 'hoja' ? `&version=${version}&hoja=Concepto,Coste%0AServicio,${value}` : `&version=${version}&texto=${value}`;
      const visit = async (version: number, value: string) => {
        await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/${editor.url.split('?')[0]}?${at(version, value)}` });
        await until(() => run(`return document.querySelector(arguments[0])`, editor.field), editor.name);
      };
      await t.test(`${editor.name}: con algo sin guardar no se cambia de borrador; los anteriores se ofrecen todos`, async () => {
        await run('localStorage.clear()');
        await visit(5, 'P5');
        await put('Mío cinco');
        await visit(6, 'P6');
        await put('Mío seis');
        await until(() => run(`return !!localStorage.getItem(arguments[0])`, `${editor.key}:v6:actual`), 'guardado');
        // Otra ventana cambia el de la seis y aquí se sigue escribiendo.
        await run(`const [key, v] = arguments; const d = { ...JSON.parse(localStorage.getItem(key + ':actual')), saved: 99 }; ${editor.set};
          localStorage.setItem(key + ':actual', JSON.stringify(d)); localStorage.setItem(key + ':marca', '99-otra');`, `${editor.key}:v6`, 'Seis de la otra');
        await put('Mío seis, seguido');
        await says('Este borrador ha cambiado en otra ventana.');
        await click('Seguir con mi borrador');
        await says('No se ha cambiado de borrador');
        assert.equal(await text(), 'Mío seis, seguido');
        await click('Quedarme con este');
        await silent('No se ha cambiado de borrador');
        await run(FILL);
        await put('Mío seis, sin sitio. '.repeat(40).trim());
        await says('Este borrador no se está guardando.');
        await click('Seguir con mi borrador');
        await says('No se ha cambiado de borrador');
        assert.match(await text(), /^Mío seis, sin sitio/);
        await run(FREE);
        await put('Mío seis, final');
        await silent('No se ha cambiado de borrador');
        // Con la página en la siete hay dos anteriores.
        await visit(7, 'P7');
        assert.equal(await text(), 'P7');
        await says('Tienes 2 borradores más de esta página.');
        assert.deepEqual(await run(`return [...document.querySelectorAll('.older option')].map((o) => o.textContent)`), ['Versión 6', 'Versión 5']);
        const pick = (label: string) => run(`const s = document.querySelector('.older select'); s.value = [...s.options].find((o) => o.textContent === arguments[0]).value; s.dispatchEvent(new Event('change', { bubbles: true }));`, label);
        await pick('Versión 5');
        await click('Seguir con mi borrador');
        await until(async () => await text() === 'Mío cinco', 'el más viejo');
        await click('Ver la versión nueva');
        await until(async () => await text() === 'P7', 'la nueva');
        await click('Seguir con mi borrador');
        await until(async () => /^Mío (cinco|seis, final)$/.test(await text()), 'el elegido');
        await visit(7, 'P7');
        await pick('Versión 5');
        await click('Descartar mi borrador');
        await click('Sí, descartarlo del todo');
        await says('Tienes un borrador sobre la versión 6.');
      });
    }
  } finally {
    if (session) await fetch(`http://127.0.0.1:${driverPort}/session/${session}`, { method: 'DELETE' }).catch(() => undefined);
    driver?.kill();
    await vite.close();
  }
});

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createNetServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address() as AddressInfo;
      server.close(() => resolve(port));
    });
  });
}
