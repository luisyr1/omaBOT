// Editor con formato (#1248) en un navegador real. Lo que se comprueba es que no se pierde texto: tras
// cada acción, lo que hay en pantalla, el valor del editor y el borrador guardado son el mismo Markdown.
// Un `textarea` normal hace de árbitro: recibe las mismas teclas al azar y tiene que acabar igual.
// Con OMABOT_DOCUMENT_CAPTURES=<carpeta> guarda capturas.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer as createNetServer, type AddressInfo } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const DOC = `# Plan de enero

Texto con **negrita**, *cursiva*, \`código\` y [un enlace](https://ejemplo.test/a).

- uno
- dos

> una cita

| A | B |
| --- | --- |
| 1 | **2** |

\`\`\`sh
ls **no**
\`\`\`
fin 👩‍👩‍👧 ñandú`;

test('Documento con formato: escribir, componer, pegar, deshacer y pedir sin perder una letra', { timeout: 240_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_DOCUMENT_CAPTURES;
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
        await new Promise((resolve) => setTimeout(resolve, 40));
      }
      throw new Error(`Tiempo agotado: ${what}`);
    };
    await until(async () => (await wd('GET', '/status')).ready, 'chromedriver');
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
      args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars'],
    } } } })).sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const cdp = (cmd: string, params: unknown) => command('POST', '/goog/cdp/execute', { cmd, params });
    const run = <T = any>(script: string, ...args: unknown[]): Promise<T> => command('POST', '/execute/sync', { script, args });

    // Teclas de verdad, por el mismo camino que las del sistema.
    const KEYS: Record<string, [number, string?]> = {
      Backspace: [8], Delete: [46], ArrowLeft: [37], ArrowRight: [39], ArrowUp: [38], ArrowDown: [40], Home: [36], End: [35],
      ' ': [32, ' '], Enter: [13, '\r'], Tab: [9], Escape: [27], F8: [119],
    };
    const press = async (combo: string) => {
      const parts = combo.split('+');
      const key = parts.pop()!;
      const modifiers = parts.reduce((sum, part) => sum + { Alt: 1, Control: 2, Shift: 8 }[part]!, 0);
      const [code, text] = KEYS[key] ?? [key.toUpperCase().charCodeAt(0)];
      const base = { key, code: KEYS[key] ? key : /\d/.test(key) ? `Digit${key}` : `Key${key.toUpperCase()}`, windowsVirtualKeyCode: code, modifiers };
      await cdp('Input.dispatchKeyEvent', { type: text ? 'keyDown' : 'rawKeyDown', ...base, ...(text ? { text } : {}) });
      await cdp('Input.dispatchKeyEvent', { type: 'keyUp', ...base });
    };
    const type = async (text: string) => {
      for (const char of text) {
        if (char === '\n') await press('Enter');
        else await cdp('Input.dispatchKeyEvent', { type: 'char', text: char });
      }
    };
    const ED = `document.querySelector('#document-draft-text')`;
    const state = () => run<{ value: string; screen: string; saved: string; start: number; end: number }>(`
      const e = ${ED};
      return { value: e.value, screen: e.textContent, start: e.selectionStart, end: e.selectionEnd,
        saved: JSON.parse(localStorage.getItem('omabot.document-draft.v1:canal-origen:documento-prueba:actual') ?? '{}').markdown ?? e.value };`);
    /** El invariante: pantalla, editor y borrador guardado dicen lo mismo. */
    const text = async (what: string) => {
      let now = await state();
      // Lo tecleado se guarda al parar un instante.
      await until(async () => (now = await state()).saved === now.value, `${what}: el borrador guardado es el Markdown`);
      assert.equal(now.screen, now.value, `${what}: la pantalla es el Markdown`);
      return now.value;
    };
    const put = (value: string, start = value.length, end = start) => run(`const e = ${ED}; e.value = arguments[0]; e.dispatchEvent(new Event('input'));
      e.focus(); e.setSelectionRange(arguments[1], arguments[2]);`, value, start, end);
    const size = (width: number, height = 900) => cdp('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
    const shot = async (name: string) => {
      if (!captures) return;
      await mkdir(captures, { recursive: true });
      await writeFile(path.join(captures, `${name}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
    };
    const open = async (width = 1280) => {
      await size(width);
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/document-draft.html` });
      await until(() => run(`return !!${ED}`), 'editor');
    };
    await open();

    await t.test('teclas al azar: acaba exactamente como un textarea', async () => {
      await run(`const t = document.createElement('textarea'); t.id = 'arbitro'; t.style.cssText = 'position:fixed;left:0;top:0;width:900px;height:300px;z-index:99'; t.hidden = true; document.body.append(t);`);
      let seed = Number(process.env.OMABOT_DOCUMENT_SEED ?? 11);
      const next = (n: number) => { seed = (seed * 1664525 + 1013904223) >>> 0; return Math.floor(seed / 2 ** 32 * n); };
      const actions = ['a', '*', '**', '#', '# ', '`', ' ', ' ', '-', '> ', '|', 'ñ', '🙂', '_', '[x](https://a.test)', 'Shift+Enter', 'Shift+Enter',
        'Backspace', 'Backspace', 'Backspace', 'Delete', 'Delete', 'ArrowLeft', 'ArrowLeft', 'ArrowRight', 'Shift+ArrowLeft', 'Shift+ArrowLeft', 'Shift+ArrowRight',
        'Control+Home', 'Control+End', 'Control+Shift+Home'];
      for (let round = 0; round < 6; round++) {
        const begin = [DOC, '', '**a**\n\n***b***\n', '- \n- a\n\n', '# T\r\n\r\nx', '|a|b|\n|---|---|\n|1|2|\n'][round];
        const at = next(begin.length + 1);
        const steps = Array.from({ length: 45 }, () => actions[next(actions.length)]).filter((step) => step !== 'Control+Shift+Home' || next(4) === 0);
        const results: { value: string; start: number; end: number }[][] = [];
        for (const field of ['#document-draft-text', '#arbitro']) {
          // El textarea normaliza \r\n al recibirlo: el documento con ese salto se compara ya normalizado.
          const source = begin.replaceAll('\r\n', '\n');
          await run(`const [field, value, at] = arguments; const t = document.querySelector('#arbitro'); t.hidden = field !== '#arbitro';
            const e = document.querySelector(field); e.value = value; if (field !== '#arbitro') e.dispatchEvent(new Event('input')); e.focus(); e.setSelectionRange(at, at);`, field, source, Math.min(at, source.length));
          const seen: typeof results[number] = [];
          for (const step of steps) {
            if (/^(Shift|Control)\+|^(Backspace|Delete|Arrow)/.test(step)) await press(step);
            else await type(step);
            seen.push(await run(`const e = document.querySelector(arguments[0]); return { value: e.value, start: e.selectionStart, end: e.selectionEnd };`, field));
          }
          results.push(seen);
        }
        const bad = results[0].findIndex((mine, i) => JSON.stringify(mine) !== JSON.stringify(results[1][i]));
        assert.equal(bad, -1, `ronda ${round}, tras «${steps[bad]}» desde ${JSON.stringify(results[1][bad - 1])}: ${JSON.stringify(results[0][bad])} en vez de ${JSON.stringify(results[1][bad])}`);
        await text(`ronda ${round}`);
      }
      await run(`document.querySelector('#arbitro').remove()`);
    });

    await t.test('tildes e IME: componer, confirmar, cancelar y componer sobre varias líneas', async () => {
      const compose = (value: string) => cdp('Input.imeSetComposition', { text: value, selectionStart: value.length, selectionEnd: value.length });
      const commit = (value: string) => cdp('Input.insertText', { text: value });
      await put('**hola** mundo\n\n- uno\n- dos', 6);
      await compose('´');
      await compose('n');
      await compose('に');
      await commit('日本');
      assert.equal(await text('componer en negrita'), '**hola日本** mundo\n\n- uno\n- dos');
      assert.deepEqual(await run(`const e = ${ED}; return [e.selectionStart, e.selectionEnd]`), [8, 8]);
      await type('é');
      assert.equal(await text('escribir detrás'), '**hola日本é** mundo\n\n- uno\n- dos');
      await compose('x');
      await compose('');
      assert.equal(await text('cancelar'), '**hola日本é** mundo\n\n- uno\n- dos');
      // Sobre una selección que cruza bloques, solo se va lo seleccionado.
      await put('# Título\n\n- uno\n- dos\nfin', 4, 18);
      await compose('ka');
      await commit('か');
      assert.equal(await text('componer sobre varias líneas'), '# Tíかdos\nfin');
      await press('Control+z');
      assert.equal(await text('deshacer la composición'), '# Título\n\n- uno\n- dos\nfin');
      // En una línea vacía y en la última, que no tienen texto donde apoyarse.
      for (const [source, at] of [['a\n\nb', 2], ['a\n', 2], ['', 0]] as const) {
        await put(source, at);
        await compose('o');
        await commit('ó');
        assert.equal(await text(`componer en vacío ${JSON.stringify(source)}`), `${source.slice(0, at)}ó${source.slice(at)}`);
      }
    });

    await t.test('deshacer hasta el principio y rehacer hasta el final', async () => {
      await put(DOC, 16);
      await type('Hola que tal\n- a\nb\n\nfin ');
      await press('Shift+ArrowLeft');
      await press('Backspace');
      await press('Control+b');
      const last = await text('escrito');
      assert.ok(last.includes('- a\n- b\n**fin'), `Intro sigue la lista y sale de ella al repetirlo: ${JSON.stringify(last)}`);
      let guard = 0;
      while (await run(`return ${ED}.value`) !== DOC && guard++ < 60) await press('Control+z');
      assert.equal(await text('deshecho del todo'), DOC);
      assert.ok(guard > 3 && guard < 25, `deshace por palabras, no letra a letra ni todo de golpe (${guard})`);
      for (let i = 0; i < guard; i++) await press('Control+Shift+z');
      assert.equal(await text('rehecho'), last);
    });

    await t.test('copiar y cortar llevan el Markdown; pegar entra como texto', async () => {
      await put(DOC, 0, DOC.length);
      const copied = await run(`const e = ${ED}; const data = new DataTransfer(); e.dispatchEvent(new ClipboardEvent('copy', { clipboardData: data, bubbles: true, cancelable: true })); return data.getData('text/plain')`);
      assert.equal(copied, DOC);
      const paste = (plain: string, html = '') => run(`const data = new DataTransfer(); data.setData('text/plain', arguments[0]); if (arguments[1]) data.setData('text/html', arguments[1]);
        ${ED}.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));`, plain, html);
      await put('a b', 2);
      await paste('<b>x</b>\r\n\t- y', '<img src=x onerror=alert(1)><b>x</b>');
      assert.equal(await text('pegado'), 'a <b>x</b>\n\t- yb');
      assert.equal(await run(`return ${ED}.querySelectorAll('b, img, script').length`), 0, 'nada de lo pegado se vuelve HTML');
      await run(`${ED}.setSelectionRange(0, 11); ${ED}.dispatchEvent(new ClipboardEvent('cut', { clipboardData: new DataTransfer(), bubbles: true, cancelable: true }))`);
      assert.equal(await text('cortado'), '\t- yb');
      await press('Control+z');
      assert.equal(await text('deshacer cortar'), 'a <b>x</b>\n\t- yb');
      // Borrar todo de una vez, y volver.
      await run(`${ED}.setSelectionRange(0, 999)`);
      await press('Delete');
      assert.equal(await text('vacío'), '');
      await press('Control+z');
      assert.equal(await text('de vuelta'), 'a <b>x</b>\n\t- yb');
    });

    await t.test('ratón y flechas: se cae donde se ve, y los signos salen solo en la línea del cursor', async () => {
      await put(DOC, DOC.length);
      const hidden = () => run(`return [...${ED}.querySelectorAll('.h1 .mark, .strong.mark, .p .mark')].filter((el) => el.offsetWidth > 0).length`);
      await run(`${ED}.setSelectionRange(${DOC.length}, ${DOC.length})`);
      assert.equal(await hidden(), 0, 'lejos del cursor no hay signos');
      const word = await run(`const el = ${ED}.querySelector('.p .strong'); const box = el.getBoundingClientRect(); return [box.left + 12, box.top + box.height / 2]`);
      for (const count of [1, 2]) for (const kind of ['mousePressed', 'mouseReleased']) {
        await cdp('Input.dispatchMouseEvent', { type: kind, x: word[0], y: word[1], button: 'left', clickCount: count });
      }
      assert.equal(await run(`const e = ${ED}; return e.value.slice(e.selectionStart, e.selectionEnd)`), 'negrita', 'doble clic elige la palabra');
      await until(async () => await hidden() > 0, 'los signos aparecen en su línea');
      assert.equal(await run(`const e = ${ED}; return e.value.slice(e.selectionStart, e.selectionEnd)`), 'negrita', 'y la selección no se mueve');
      // Bajar línea a línea pasa por todo el documento sin atascarse ni escribir nada.
      await run(`${ED}.setSelectionRange(0, 0)`);
      const seen: number[] = [];
      for (let i = 0; i < 24; i++) { await press('ArrowDown'); seen.push(await run(`return ${ED}.selectionStart`)); }
      assert.ok(seen.every((at, i) => !i || at >= seen[i - 1]), `solo baja: ${seen}`);
      assert.ok(seen.at(-1)! >= DOC.lastIndexOf('fin'), `llega al final: ${seen}`);
      for (let i = 0; i < 24; i++) await press('ArrowUp');
      assert.ok(await run(`return ${ED}.selectionStart`) <= 15, 'y vuelve arriba');
      assert.equal(await text('tras moverse'), DOC);
    });

    await t.test('formato con teclado y barra: un solo paso de deshacer cada orden', async () => {
      await put('uno dos\ntres', 4, 7);
      await press('Control+b');
      assert.equal(await text('negrita'), 'uno **dos**\ntres');
      assert.equal(await run(`return document.querySelector('[aria-label="Negrita"]').getAttribute('aria-pressed')`), 'true');
      await press('Control+b');
      await press('Control+i');
      assert.equal(await text('cursiva'), 'uno *dos*\ntres');
      await press('Control+z');
      await press('Control+Alt+2');
      assert.equal(await text('título'), '## uno dos\ntres');
      await run(`const s = document.querySelector('[aria-label="Estilo del párrafo"]'); s.value = '0'; s.dispatchEvent(new Event('change', { bubbles: true }))`);
      await press('Control+Shift+8');
      assert.equal(await text('lista'), '- uno dos\ntres');
      await press('Control+Shift+k');
      await until(() => run(`return document.activeElement.id === 'document-pop-field'`), 'campo del enlace');
      await type('javascript:x');
      await press('Enter');
      assert.match(await run(`return document.querySelector('#document-pop-problem').textContent`), /https:\/\//);
      assert.equal(await text('enlace no admitido'), '- uno dos\ntres');
      await run(`const f = document.activeElement; f.value = 'https://ejemplo.test/x'; f.dispatchEvent(new Event('input', { bubbles: true }))`);
      await press('Enter');
      assert.equal(await text('enlace'), '- uno [dos](https://ejemplo.test/x)\ntres');
      assert.equal(await run(`return document.activeElement === ${ED}`), true, 'el foco vuelve al documento');
    });

    await t.test('menú de la selección: comentar y dejar la petición en el chat, sin enviarla', async () => {
      await put(DOC, 17, 22);
      await until(() => run(`return document.querySelector('.pop button')`), 'menú');
      // Mayús+Tab lleva del texto al menú: no hace falta el ratón.
      await press('Shift+Tab');
      assert.equal(await run('return document.activeElement.textContent.trim()'), 'Pedir un cambio al bot');
      await press('Shift+Tab');
      await press('Enter');
      await until(() => run(`return document.activeElement.id === 'document-pop-field'`), 'campo del comentario');
      await type('Aclarar');
      await press('Enter');
      assert.deepEqual(await run(`return [...document.querySelectorAll('.comments li')].map((li) => [li.querySelector('blockquote').textContent, li.querySelector('p').textContent])`), [['Texto', 'Aclarar']]);
      assert.equal(await run(`return document.activeElement === ${ED}`), true);
      const ask = async (words: string) => {
        await run(`${ED}.setSelectionRange(29, 36)`);
        await press('Control+Alt+p');
        await until(() => run(`return document.activeElement.id === 'document-pop-field'`), 'campo de la petición');
        assert.equal(await run(`return ${ED}.querySelector('mark.held')?.textContent`), 'negrita', 'lo elegido se sigue viendo');
        await type(words);
        await press('Enter');
      };
      await ask('Más breve');
      await until(() => run(`return document.body.textContent.includes('Petición escrita en el chat. No se ha enviado nada')`), 'aviso');
      const draft = await run<string>(`return window.__documentDraftTest.chat()`);
      assert.match(draft, /«Documento de prueba»[\s\S]*\n> negrita\n[\s\S]*Qué quiero: Más breve[\s\S]*Referencia D-\w{6}/);
      await ask('Otra cosa');
      assert.match(await run(`return document.querySelector('#document-pop-problem').textContent`), /ya tienes algo a medias/);
      assert.equal(await run(`return window.__documentDraftTest.chat()`), draft, 'lo que había en el chat no se toca');
      assert.equal(await run('return window.__documentDraftTest.calls.length'), 0, 'nada se envía');
      await press('Escape');
      assert.equal(await text('tras comentar y pedir'), DOC);
    });

    const button = (label: string) => run(`const b = [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === arguments[0]); b.click();`, label);
    /** El botón enfocado dentro de una propuesta, que vive en su propio árbol. */
    const focusedChoice = () => run<string>(`return document.activeElement?.shadowRoot?.activeElement?.getAttribute('aria-label') ?? document.activeElement?.id ?? ''`);
    const shown = () => run<{ old: string[]; fresh: string[]; boxes: number }>(`const e = ${ED}; return {
      old: [...e.querySelectorAll('mark.change')].map((el) => el.textContent), boxes: e.querySelectorAll('[data-part="controls"]').length,
      fresh: [...e.querySelectorAll('.extra')].flatMap((el) => [...el.shadowRoot.querySelectorAll('ins, .new')].map((n) => n.textContent)) }`);

    await t.test('la respuesta a lo pedido vuelve a su sitio, se ve allí y solo la aplica la persona', async () => {
      await run('localStorage.clear()');
      await open();
      const source = '# Plan\n\nUna propuesta anual para la web. **Otra** frase.\n\nFin.\n';
      const ask = async (quote: string, words: string) => {
        const at = await run(`return ${ED}.value.indexOf(arguments[0])`, quote);
        await run(`${ED}.focus(); ${ED}.setSelectionRange(arguments[0], arguments[1])`, at, at + quote.length);
        await press('Control+Alt+p');
        await until(() => run(`return document.activeElement.id === 'document-pop-field'`), 'campo de la petición');
        await type(words);
        await press('Enter');
      };
      await put(source);
      await ask('propuesta anual para la web', 'Más concreto');
      await until(() => run(`return document.querySelector('.asks')?.textContent.includes('Más concreto')`), 'petición apuntada');
      assert.equal(await run(`return [...document.querySelectorAll('.asks button')].map((b) => b.textContent.trim()).join()`), 'Ir al chat,Olvidar', 'sin enviar, no hay respuesta que traer');
      const id = await run<string>(`return window.__documentDraftTest.sendChat()`);
      await until(() => button('Traer la respuesta').then(() => true), 'botón');
      await until(() => run(`return document.querySelector('.asks').textContent.includes('aún no ha respondido')`), 'espera');
      // Contesta a otra cosa: no vale. Y luego a la petición, con charla alrededor.
      await run(`window.__documentDraftTest.answerTo('otro', '\`\`\`markdown\\nMAL\\n\`\`\`')`);
      await run(`window.__documentDraftTest.answerTo(arguments[0], 'Claro, aquí va:\\n\`\`\`markdown\\npropuesta de doce meses para la web\\n\`\`\`\\n¿Algo más?')`, id);
      // Mientras, se escribe antes del fragmento: lo pedido se sigue encontrando.
      await run(`${ED}.focus(); ${ED}.setSelectionRange(6, 6)`);
      await type(' B');
      await button('Traer la respuesta');
      await until(async () => await focusedChoice() === 'Cambio 1 propuesto por el bot', 'el foco llega al cambio');
      // El foco está en el cambio, no en «Aceptar»: una tecla que ya venía de camino no lo acepta.
      for (const key of ['Enter', ' ', 'Enter']) await press(key);
      const before = source.replace('# Plan', '# Plan B');
      assert.equal(await text('con la propuesta delante'), before, 'nada se aplica solo');
      assert.deepEqual(await shown(), { old: ['anual'], fresh: ['de doce meses'], boxes: 1 }, 'lo viejo y lo nuevo, en su frase');
      await shot('propuesta-en-el-texto');
      await press('Tab');
      assert.equal(await focusedChoice(), 'Aceptar el cambio 1');
      await press('Enter');
      const after = before.replace('anual', 'de doce meses');
      await until(async () => (await state()).value === after, 'aceptado');
      assert.equal(await text('aceptado'), after);
      assert.equal(await focusedChoice(), 'document-draft-text', 'tras el último, se sigue escribiendo');
      assert.equal(await run(`return document.querySelector('.asks')`), null, 'la petición ya está atendida');
      // El fragmento cambia después de pedirlo: se dice y no se aplica.
      await ask('Otra', 'En mayúsculas');
      await run(`window.__documentDraftTest.sendChat('\`\`\`markdown\\nOTRA\\n\`\`\`')`);
      await run(`const at = ${ED}.value.indexOf('Otra') + 2; ${ED}.focus(); ${ED}.setSelectionRange(at, at)`);
      await type('x');
      const edited = after.replace('Otra', 'Otxra');
      await button('Traer la respuesta');
      await until(() => run(`return document.querySelector('.asks')?.textContent.includes('ha cambiado desde que lo pediste')`), 'aviso de desfase');
      assert.equal(await text('desfasada'), edited);
      assert.deepEqual(await run(`return [...document.querySelectorAll('.hunks > li')].at(-1).classList[0] + [...document.querySelectorAll('.hunks > li:last-child button')].map((b) => b.textContent.trim())`), 'conflictRechazar', 'solo se puede descartar');
    });

    await t.test('en un grupo, si no se mencionó a nadie, la persona elige antes de traer la respuesta de otro bot', async () => {
      await run('localStorage.clear()');
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/document-draft.html?grupo` });
      await until(() => run(`return !!${ED}`), 'grupo');
      await put('Uno dos tres.', 4, 7);
      await press('Control+Alt+p');
      await until(() => run(`return document.activeElement.id === 'document-pop-field'`), 'campo');
      await type('x');
      await press('Enter');
      await until(() => run(`return document.querySelector('.asks')`), 'petición');
      await run(`const t = window.__documentDraftTest; t.sendChat(); t.answerTo(t.say('@Revisor, ¿qué hora es?'), 'Las cinco', 'revisor')`);
      await button('Traer la respuesta');
      await until(() => run(`return document.querySelector('.asks')?.textContent.includes('No mencionaste a ningún bot')`), 'aviso');
      assert.equal((await shown()).boxes, 0, 'no se carga sola');
      assert.match(await run(`return document.querySelector('.choices').textContent`), /Las cinco/);
      await button('Traer esta');
      await until(async () => (await shown()).boxes === 1, 'la elige la persona');
      assert.equal(await text('sin decidir'), 'Uno dos tres.');
    });

    await t.test('propuestas en el texto: F8 recorre, se decide junto al cambio y escribir no las rompe', async () => {
      await run('localStorage.clear()');
      await open();
      const source = 'Primera línea de texto normal.\n\n- uno\n- dos\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n\nÚltima línea del documento.\n';
      const proposal = source.replace('normal', 'corriente').replace('- dos\n', '- dos\n- tres\n').replace('| 1 | 2 |', '| 1 | 9 |').replace('Última línea del documento.', 'Un cierre\n\ndistinto **por completo**.');
      await put(source, 0);
      await run(`const t = document.querySelector('#document-proposal-text'); t.value = arguments[0]; t.dispatchEvent(new Event('input', { bubbles: true }))`, proposal);
      await button('Revisar propuesta');
      await until(async () => (await shown()).boxes === 4, 'cuatro cambios');
      assert.deepEqual(await shown(), { old: ['normal', '2', 'Última línea del documento.'], fresh: ['corriente', '- tres', '9', 'Un cierre\n\ndistinto **por completo**.'], boxes: 4 });
      assert.equal(await text('con cuatro propuestas'), source, 'lo propuesto se ve, pero no es texto del documento');
      await shot('propuestas-en-el-texto');
      await run(`${ED}.focus(); ${ED}.setSelectionRange(0, 0)`);
      // Escribir y borrar en otra línea no molesta a las propuestas.
      await run(`const at = ${ED}.value.indexOf('uno') + 3; ${ED}.setSelectionRange(at, at)`);
      await type('fin');
      assert.equal((await shown()).boxes, 4);
      for (let i = 0; i < 3; i++) await press('Backspace');
      await press('Control+Home');
      const order: string[] = [];
      await press('F8');
      for (let i = 0; i < 5; i++) { order.push(await focusedChoice()); await press('F8'); }
      assert.deepEqual(order, [1, 2, 3, 4, 1].map((id) => `Cambio ${id} propuesto por el bot`));
      await press('Shift+F8');
      const at = (id: number) => `Cambio ${id} propuesto por el bot`;
      assert.equal(await focusedChoice(), at(1));
      await press('Tab');
      // Intro mantenido: acepta este y ninguno más, aunque el foco pase al siguiente.
      const enter = { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' };
      await cdp('Input.dispatchKeyEvent', enter);
      for (let i = 0; i < 6; i++) { await new Promise((resolve) => setTimeout(resolve, 60)); await cdp('Input.dispatchKeyEvent', { ...enter, autoRepeat: true }); }
      await cdp('Input.dispatchKeyEvent', { ...enter, type: 'keyUp', text: undefined });
      await until(async () => await focusedChoice() === at(2), 'pasa al siguiente');
      assert.equal((await shown()).boxes, 3, 'solo se ha aceptado uno');
      await press('Tab');
      await press('Tab');
      assert.equal(await focusedChoice(), 'Rechazar el cambio 2');
      await new Promise((resolve) => setTimeout(resolve, 600)); // Entre dos decisiones hace falta medio segundo.
      await press('Enter');
      await until(async () => await focusedChoice() === at(3), 'y al siguiente');
      await new Promise((resolve) => setTimeout(resolve, 600)); // Entre dos decisiones hace falta medio segundo.
      await press('Tab');
      await press('Enter');
      await until(async () => await focusedChoice() === at(4), 'hasta el último');
      await press('Escape');
      assert.equal(await focusedChoice(), 'document-draft-text');
      const partial = source.replace('normal', 'corriente').replace('| 1 | 2 |', '| 1 | 9 |');
      assert.equal(await text('tres decididos'), partial);
      // Editar encima de lo propuesto lo deja en conflicto: no se pisa lo que se acaba de escribir.
      await run(`const at = ${ED}.value.indexOf('Última') + 2; ${ED}.setSelectionRange(at, at)`);
      await type('x');
      await until(async () => (await shown()).boxes === 0, 'sin botones');
      assert.equal(await text('conflicto'), partial.replace('Última', 'Úlxtima'));
      assert.match(await run(`return document.querySelector('.hunks > li:last-child').textContent`), /En conflicto/);
      assert.equal(await run('return window.__documentDraftTest.calls.length'), 0);
    });

    await t.test('lo propuesto se ve con su formato y sin signos; lo que así no se nota se dice', async () => {
      await run('localStorage.clear()');
      await open();
      const source = 'Una propuesta de **mantenimiento anual** para la web.\n\n- uno\n- dos\n\nEntrega el lunes.\n\nMira [la guía](https://ejemplo.test/a).\n\n# Precio\n';
      const proposal = source.replace('anual', 'de *doce* meses').replace('- dos\n', '- dos\n- tres **fijos**\n').replace('el lunes', '**el lunes**').replace('test/a', 'test/b').replace('# Precio', '## Precio');
      await put(source, 0);
      await run(`const t = document.querySelector('#document-proposal-text'); t.value = arguments[0]; t.dispatchEvent(new Event('input', { bubbles: true }))`, proposal);
      await button('Revisar propuesta');
      await until(async () => (await shown()).boxes === 5, 'cinco cambios');
      await run('document.activeElement.blur()');
      type Seen = { line: string; fresh: string[]; notes: string[]; bold: string[]; bullet: string | null };
      const seen = await run<Seen[]>(`return [...${ED}.querySelectorAll('[data-part="controls"]')].map((host) => {
        const line = host.closest('.line'), box = host.shadowRoot, ins = [...line.querySelectorAll('.extra.inline')].map((el) => el.shadowRoot);
        const bullet = box.querySelector('.new .bullet');
        return { line: line.innerText.trim(), fresh: [...ins.map((el) => el.querySelector('ins').innerText), ...[...box.querySelectorAll('.new')].map((el) => el.innerText.trim())],
          notes: [...box.querySelectorAll('.notes li')].map((el) => el.textContent),
          bold: [...ins, box].flatMap((el) => [...el.querySelectorAll('.strong, .em')].filter((n) => n.offsetWidth).map((n) => n.className + ':' + n.innerText)),
          bullet: bullet && getComputedStyle(bullet, '::before').content };
      })`);
      assert.deepEqual(seen.map(({ line }) => line), ['Una propuesta de mantenimiento anual para la web.', '- dos', 'Entrega el lunes.', 'Mira la guía.', 'Precio'], 'ningún signo a la vista');
      assert.deepEqual(seen.map(({ fresh }) => fresh), [['de doce meses'], ['- tres fijos'], [], [], []]);
      assert.deepEqual(seen.map(({ notes }) => notes), [[], [], ['Pasa a negrita: «el lunes»'],
        ['Enlace nuevo: https://ejemplo.test/b', 'Enlace que se quita: https://ejemplo.test/a'], ['Pasa de título 1 a título 2: «Precio»']]);
      assert.deepEqual(seen[0].bold, ['strong:de ', 'em strong:doce', 'strong: meses']);
      assert.deepEqual([seen[1].bold, seen[1].bullet], [['strong:fijos'], '"•"'], 'la línea nueva de la lista lleva su viñeta');
      assert.equal(await text('sin decidir'), source);
      await shot('propuestas-con-formato');
    });

    await t.test('una línea en blanco que entra o sale se dice en su sitio, al lector y en la lista de abajo', async () => {
      for (const [source, proposal, title, note] of [
        ['Uno\nDos sigue\n', 'Uno\n\nDos sigue\n', 'Cambio 1: se añade', 'Se añade una línea en blanco'],
        ['Uno\n\nDos sigue\n', 'Uno\nDos sigue\n', 'Cambio 1: se quita', 'Se quita una línea en blanco'],
        ['Uno\n\nDos sigue\n', 'Uno\nDos sigue bien\n', null, 'Se quita una línea en blanco'],
        ['Uno\nDos\n', 'Uno\n', 'Cambio 1: se quita lo tachado', null],
      ]) {
        await run('localStorage.clear()');
        await open();
        await put(source!, 0);
        await run(`const t = document.querySelector('#document-proposal-text'); t.value = arguments[0]; t.dispatchEvent(new Event('input', { bubbles: true }))`, proposal);
        await button('Revisar propuesta');
        await until(async () => (await shown()).boxes >= 1, 'el cambio');
        const seen = await run<{ titles: string[]; notes: string[]; told: string; below: string }>(`const boxes = [...${ED}.querySelectorAll('[data-part="controls"]')].map((host) => host.shadowRoot);
          const all = (selector) => boxes.flatMap((box) => [...box.querySelectorAll(selector)].map((el) => el.textContent));
          return { titles: all('.row span'), notes: all('.notes li'), told: all('.sr-only').join(' '), below: document.querySelector('.hunks').textContent };`);
        if (title) assert.deepEqual(seen.titles, [title]);
        else assert.ok(seen.titles.every((text) => !text.includes('tachado') || seen.titles.length > 1), seen.titles.join());
        if (note) assert.ok(seen.notes.includes(note) && seen.told.includes(note) && seen.below.includes(note), JSON.stringify(seen));
        else assert.deepEqual(seen.notes, []);
      }
    });

    await t.test('doble clic en «Aceptar» acepta uno, aunque el siguiente caiga debajo del puntero', async () => {
      await run('localStorage.clear()');
      await open();
      const source = Array.from({ length: 6 }, (_, i) => `linea ${i}`).join('\n\n');
      await put(source, 0);
      await run(`const t = document.querySelector('#document-proposal-text'); t.value = arguments[0]; t.dispatchEvent(new Event('input', { bubbles: true }))`, source.replace(/linea/g, 'renglon'));
      await button('Revisar propuesta');
      await until(async () => (await shown()).boxes === 6, 'seis cambios');
      const spot = () => run<[number, number]>(`const b = [...document.querySelectorAll('.hunks button')].find((b) => b.textContent.trim() === 'Aceptar'); b.scrollIntoView({ block: 'center' }); const box = b.getBoundingClientRect(); return [box.left + 20, box.top + 10]`);
      const pending = () => run<number>(`return document.querySelectorAll('.hunks > li.pending').length`);
      const place = await spot();
      const click = async (count: number) => { for (const kind of ['mousePressed', 'mouseReleased']) await cdp('Input.dispatchMouseEvent', { type: kind, x: place[0], y: place[1], button: 'left', clickCount: count }); };
      await click(1);
      await click(2);
      assert.equal(await pending(), 5);
      // En el texto: tras aceptar, el siguiente ocupa el sitio y el segundo clic no puede decidirlo.
      await run(`document.querySelector('.hunks').scrollIntoView(); const host = document.querySelector('[data-part="controls"]'); const [a, b] = [host.shadowRoot.querySelector('button.yes'), null];
        const fire = (el, detail) => el.dispatchEvent(new MouseEvent('click', { bubbles: true, composed: true, cancelable: true, detail, clientX: 300, clientY: 300 }));
        fire(a, 1); const next = [...document.querySelectorAll('[data-part="controls"]')].map((h) => h.shadowRoot.querySelector('button.yes')).find((b) => b !== a); fire(next, 1);`);
      await new Promise((resolve) => setTimeout(resolve, 150));
      assert.equal(await pending(), 4);
    });

    await t.test('en la hoja, Intro mantenido tampoco acepta las celdas siguientes', async () => {
      await run('localStorage.clear()');
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/spreadsheet-draft.html` });
      await until(() => run(`return document.querySelector('#cell-1-2')`), 'hoja');
      await run(`const t = document.querySelector('#sheet-proposal'); t.value = 'A,B,C\\nD,E,F'; t.dispatchEvent(new Event('input', { bubbles: true }))`);
      await button('Revisar propuesta');
      const pending = () => run<number>(`return document.querySelectorAll('[data-proposal-action]').length`);
      await until(async () => await pending() === 6, 'seis celdas');
      // El foco llega al cambio; el botón es el paso siguiente.
      await until(() => run(`const change = document.activeElement.closest('[data-change]'); change?.querySelector('[data-proposal-action]').focus(); return !!change`), 'primer cambio');
      const enter = { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' };
      await cdp('Input.dispatchKeyEvent', enter);
      for (let i = 0; i < 5; i++) { await new Promise((resolve) => setTimeout(resolve, 50)); await cdp('Input.dispatchKeyEvent', { ...enter, autoRepeat: true }); }
      await cdp('Input.dispatchKeyEvent', { ...enter, type: 'keyUp', text: undefined });
      assert.equal(await pending(), 5);
    });

    await t.test('respuesta lenta: si la persona está escribiendo no se le quita el foco ni se acepta nada', async () => {
      await run('localStorage.clear()');
      await open();
      await put('Uno dos tres.\n\nOtro párrafo.', 4, 7);
      await press('Control+Alt+p');
      await until(() => run(`return document.activeElement.id === 'document-pop-field'`), 'campo');
      await type('x');
      await press('Enter');
      await until(() => run(`return document.querySelector('.asks')`), 'petición');
      await run(`window.__documentDraftTest.sendChat('\`\`\`markdown\\nDOS\\n\`\`\`'); window.__documentDraftTest.slow(700)`);
      await run(`const b = [...document.querySelectorAll('.asks button')].find((b) => b.textContent.trim() === 'Traer la respuesta'); b.focus(); b.click()`);
      await run(`const e = ${ED}; e.focus(); e.setSelectionRange(e.value.length, e.value.length)`);
      for (const char of ' y sigo escribiendo seguido ') { await type(char); await new Promise((resolve) => setTimeout(resolve, 45)); }
      await until(() => run(`return document.querySelector('.asks')?.textContent.includes('Pulsa F8 para verla')`), 'aviso');
      await type('más ');
      assert.equal(await focusedChoice(), 'document-draft-text', 'el foco sigue en el texto');
      assert.equal(await text('mientras llegaba'), 'Uno dos tres.\n\nOtro párrafo. y sigo escribiendo seguido más ');
      assert.equal((await shown()).boxes, 1);
      await press('F8');
      assert.equal(await focusedChoice(), 'Cambio 1 propuesto por el bot');
    });

    await t.test('cambio de fuera con el campo de enlace abierto: el enlace cae en el texto elegido', async () => {
      await put('Primero. Ver la web aquí.', 13, 19);
      assert.equal(await run(`const e = ${ED}; return e.value.slice(e.selectionStart, e.selectionEnd)`), 'la web');
      await press('Control+Shift+k');
      await until(() => run(`return document.activeElement.id === 'document-pop-field'`), 'campo del enlace');
      await run(`const e = ${ED}; const field = document.activeElement; e.value = 'Algo nuevo delante. ' + e.value; e.dispatchEvent(new Event('input')); field.focus()`);
      await type('https://ejemplo.test/a');
      await press('Enter');
      assert.equal(await text('enlace tras el cambio'), 'Algo nuevo delante. Primero. Ver [la web](https://ejemplo.test/a) aquí.');
    });

    await t.test('nada se acepta sin verse: direcciones, letras ocultas y lo que va detrás de una valla', async () => {
      await run('localStorage.clear()');
      await open();
      const source = 'Lee [la guía](https://ejemplo.test/buena) hoy.\n\nPaga a Ana.\n\n```js\nx\n```\n\nFin.';
      await put(source, 0);
      const proposal = source.replace('ejemplo.test/buena', 'otro.test/mala').replace('Ana', 'A\u200bna').replace('```js', '```js texto escondido').replace('Fin.', 'Con [otro enlace](https://tercero.test/z) y \u202emás.');
      await run(`const t = document.querySelector('#document-proposal-text'); t.value = arguments[0]; t.dispatchEvent(new Event('input', { bubbles: true }))`, proposal);
      await button('Revisar propuesta');
      await until(async () => (await shown()).boxes === 4, 'cambios');
      await run(`document.activeElement.blur()`);
      const seen = await run<string[]>(`return [...${ED}.querySelectorAll('[data-part="controls"]')].map((host) => { const line = host.closest('.line');
        const inline = [...line.querySelectorAll('.extra.inline')].map((el) => el.shadowRoot.textContent).join(' '); return [line.innerText, inline, host.shadowRoot.querySelector('.box').innerText].join(' ¶ ') })`);
      assert.match(seen[0], /https:\/\/[\s\S]*ejemplo[\s\S]*Enlace nuevo: https:\/\/otro\.test\/mala[\s\S]*Enlace que se quita: https:\/\/ejemplo\.test\/buena/);
      assert.match(seen[1], /⟦U\+200B⟧[\s\S]*Trae un carácter que no se ve/);
      assert.match(seen[2], /```js[\s\S]*texto escondido/);
      assert.match(seen[3], /\[otro enlace\]\(https:\/\/tercero\.test\/z\) y ⟦U\+202E⟧más\./);
      const list = await run<string>(`return document.querySelector('.hunks').innerText`);
      for (const part of ['https://otro.test/mala', '⟦U+200B⟧', 'texto escondido', '⟦U+202E⟧']) assert.ok(list.includes(part), `la lista de abajo enseña ${part}`);
      const told = await run<string>(`const box = ${ED}.querySelectorAll('[data-part="controls"]')[1].shadowRoot; return box.getElementById(box.querySelector('button.yes').getAttribute('aria-describedby')).textContent`);
      assert.match(told, /Se quita: Paga a Ana\.[\s\S]*Se pone: Paga a A⟦U\+200B⟧na\./, 'el lector de pantalla oye lo que se quita y lo que se pone');
      assert.match(await run(`return document.querySelector('.proposal').innerText`), /Ctrl\+Z no deshace un cambio aceptado/);
      assert.equal(await text('sin aceptar nada'), source);
      await shot('nada-escondido');
    });

    await t.test('escribir sin parar también se guarda', async () => {
      await run('localStorage.clear()');
      await open();
      await put('a', 1);
      const saved = () => run<number>(`return (JSON.parse(localStorage.getItem('omabot.document-draft.v1:canal-origen:documento-prueba:actual') ?? '{}').markdown ?? '').length`);
      await until(async () => await saved() === 1, 'primer guardado');
      let most = 0;
      for (const begin = Date.now(); Date.now() - begin < 2600;) { await type('a'); most = Math.max(most, await saved()); }
      assert.ok(most > 5, `se ha guardado a medias (${most})`);
    });

    await t.test('sin hojas de estilo compartidas, las propuestas se ven igual', async () => {
      await run('localStorage.clear()');
      await open();
      await run(`Object.defineProperty(ShadowRoot.prototype, 'adoptedStyleSheets', { set() { throw new Error('no admitido'); } })`);
      await put('Uno dos', 0);
      await run(`const t = document.querySelector('#document-proposal-text'); t.value = 'Uno tres'; t.dispatchEvent(new Event('input', { bubbles: true }))`);
      await button('Revisar propuesta');
      await until(async () => (await shown()).boxes === 1, 'propuesta');
      assert.equal(await run(`return getComputedStyle(${ED}.querySelector('[data-part="controls"]').shadowRoot.querySelector('.row')).display`), 'flex');
    });

    await t.test('el menú de exportar se recoge al elegir y con Escape', async () => {
      const opened = () => run(`return document.querySelector('.export').open`);
      await run(`document.querySelector('.export').open = true; document.querySelector('.export button').focus()`);
      await press('Escape');
      assert.equal(await opened(), false);
      await run(`document.querySelector('.export').open = true`);
      await button('Exportar revisión a DOCX');
      assert.equal(await opened(), false);
      await until(() => run(`return document.body.textContent.includes('DOCX guardado en la Biblioteca')`), 'exportado');
    });

    await t.test('buscar encuentra sin tildes, recorre y deja el cursor en lo encontrado', async () => {
      await put('Información\n\n**informacion** y más', 0);
      await press('Control+f');
      await until(() => run(`return document.activeElement.getAttribute('aria-label') === 'Buscar en el documento'`), 'buscador');
      await type('INFORMACIÓN');
      await until(() => run(`return document.querySelector('.count').textContent === '1 de 2'`), 'recuento');
      await press('Enter');
      assert.equal(await run(`return document.querySelector('mark.now').textContent`), 'informacion');
      await press('Escape');
      assert.deepEqual(await run(`const e = ${ED}; return [document.activeElement === e, e.selectionStart, e.selectionEnd]`), [true, 15, 26]);
      await text('buscar no cambia nada');
    });

    await t.test('Leer: documento limpio y semántico, solo enlaces http(s) y nada de HTML del texto', async () => {
      await put(`${DOC}\n\n[mal](javascript:alert(1)) ![img](https://ejemplo.test/x.png) <script>1</script>\n`);
      await run(`[...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Leer').click()`);
      await until(() => run(`return document.querySelector('.doc.read h1')`), 'vista de lectura');
      const seen = await run(`const r = document.querySelector('.doc.read'); return {
        h1: r.querySelector('h1').textContent, items: r.querySelectorAll('ul > li').length, th: r.querySelectorAll('th[scope=col]').length, code: r.querySelector('pre').textContent,
        links: [...r.querySelectorAll('a')].map((a) => a.className + ' ' + a.getAttribute('href')), bad: r.querySelectorAll('img, script, iframe').length, strong: r.querySelector('strong').textContent,
        body: r.textContent, writing: ${ED}.offsetWidth }`);
      assert.deepEqual([seen.h1, seen.items, seen.th, seen.code, seen.bad, seen.strong, seen.writing], ['Plan de enero', 2, 2, 'ls **no**', 0, 'negrita', 0]);
      assert.deepEqual(seen.links, ['md-link https://ejemplo.test/a']);
      assert.ok(seen.body.includes('<script>1</script>') && seen.body.includes('[mal](javascript:alert(1))'), 'lo que no se admite queda a la vista como texto');
      await run(`[...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Escribir').click()`);
      await text('al volver a escribir');
    });

    await t.test('un salto de Windows se conserva y Retroceso lo quita entero', async () => {
      await put('uno\r\n\r\ndos', 3);
      await press('ArrowRight');
      await type('x\n');
      assert.equal(await text('CRLF'), 'uno\r\nx\r\n\r\ndos');
      await press('Backspace');
      assert.equal(await text('CRLF borrado'), 'uno\r\nx\r\ndos');
      // Soltar un texto con el ratón también respeta los saltos del documento.
      await run(`const data = new DataTransfer(); data.setData('text/plain', 'a\\nb'); const box = ${ED}.querySelector('.line').getBoundingClientRect();
        ${ED}.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true, clientX: box.left + 1, clientY: box.top + 8 }))`);
      assert.equal(await text('CRLF soltado'), 'a\r\nbuno\r\nx\r\ndos');
    });

    await t.test('cabe a 480 px en las tres pieles, con el menú dentro del papel', async () => {
      for (const skin of ['noche', 'grafito', 'calido']) {
        await open(480);
        await run(`document.documentElement.dataset.skin = arguments[0]`, skin);
        await put(DOC, DOC.indexOf('un enlace'), DOC.indexOf('un enlace') + 9);
        await until(() => run(`return document.querySelector('.pop button')`), 'menú');
        const fit = await run(`const pop = document.querySelector('.pop').getBoundingClientRect(); const paper = document.querySelector('.paper').getBoundingClientRect();
          return { page: document.documentElement.scrollWidth <= innerWidth, pop: pop.left >= paper.left && pop.right <= paper.right }`);
        assert.deepEqual(fit, { page: true, pop: true }, skin);
        await shot(`escribir-${skin}-480`);
      }
    });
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
