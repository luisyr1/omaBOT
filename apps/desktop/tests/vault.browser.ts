// Vincular 1Password (#1619) con la Bóveda real, un puente falso y datos inventados.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const SHOTS = process.env.OMABOT_SHOTS;
const [ENTER, ESCAPE, TAB, SPACE, DOWN] = ['', '', '', ' ', ''];

test('Bóveda: vincular 1Password, con todos sus estados', { timeout: 170_000 }, async (t) => {
  if (['chromedriver', 'chromium'].some((name) => spawnSync(name, ['--version'], { stdio: 'ignore' }).status !== 0)) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  let base = '';
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') { t.skip('El entorno bloquea el puerto local que necesita la prueba'); return; }
      throw error;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    const driverPort = await freePort();
    base = `http://127.0.0.1:${driverPort}`;
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`${base}${route}`, { method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } });
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:loggingPrefs': { browser: 'ALL' }, 'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1100,900'] } } } })).sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const cdp = (cmd: string, params: unknown) => command('POST', '/goog/cdp/execute', { cmd, params });
    const run = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const press = (...keys: string[]) => command('POST', '/actions', { actions: [{ type: 'key', id: 'k', actions: keys.flatMap((value) => [{ type: 'keyDown', value }, { type: 'keyUp', value }]) }] });
    const open = async (query = '') => {
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/vault.html${query}` });
      await until(() => run(`return !!document.querySelector('.manager')`));
    };
    const text = (): Promise<string> => run(`return document.querySelector('.manager').innerText`);
    const says = (words: string) => until(() => run(`return document.querySelector('.manager').innerText.includes(${JSON.stringify(words)})`), words);
    const focused = (selector: string) => until(() => run(`return document.activeElement?.matches(${JSON.stringify(selector)})`), selector);
    const click = (label: string) => until(() => run(`const b = [...document.querySelectorAll('.manager button')].find((b) => b.textContent.trim() === ${JSON.stringify(label)} && !b.disabled); b?.click(); return !!b`), label);
    const type = (selector: string, value: string) => run(`const e = document.querySelector('${selector}'); e.value = ${JSON.stringify(value)}; e.dispatchEvent(new Event('input', { bubbles: true }))`);
    const calls = (): Promise<any[]> => run(`return window.__vault.calls.filter((c) => c.type !== 'manager_list')`);
    const forget = () => run(`window.__vault.calls.length = 0`);
    const shot = async (name: string) => {
      if (!SHOTS) return;
      mkdirSync(SHOTS, { recursive: true });
      await run(`return document.fonts.ready.then(() => Promise.all(document.getAnimations().filter((a) => a.effect.getTiming().iterations !== Infinity).map((a) => a.finished.catch(() => {})))).then(() => true)`);
      writeFileSync(`${SHOTS}/${name}.png`, Buffer.from(await command('GET', '/screenshot'), 'base64'));
    };
    const search = async (value = 'portal.example') => { await click('Conectar 1Password'); await type('[data-site]', value); await click('Buscar en 1Password'); };

    await t.test('recorrido entero solo con teclado', async () => {
      await open();
      await says('Conectar 1Password');
      assert.match(await text(), /no se lee ni se guarda ninguna contraseña, y ningún bot recibe permiso todavía/);
      await shot('01-sin-vincular');
      await run(`document.querySelector('[data-open]').focus()`);
      await press(ENTER);
      await focused('[data-site]');
      await press(ENTER);
      await says('Escribe la web');
      assert.equal(await run(`return document.querySelector('[data-site]').getAttribute('aria-invalid')`), 'true');
      await press(...'https://cañera.example/entrar?token=PRIVADO');
      await says('En internet se escribe xn--caera-pta.example');
      await shot('02-web-con-ene');
      await run(`window.__vault.script('manager_select', 'hold')`);
      await press(ENTER);
      await focused('[data-wait]');
      await says('Buscando en 1Password');
      await shot('03-buscando');
      await run(`window.__vault.release({ state: 'choices', skipped: 0, items: [window.__vault.item('Fontanería Cañera')] })`);
      await focused('[data-choose]');
      assert.equal(await run(`return document.querySelector('[name=manager-entry]').checked`), true, 'la única entrada ya está elegida');
      assert.equal(await run(`return document.querySelector('[data-alias]').value`), 'cañera.example');
      await shot('04-una-entrada');
      await press(TAB, TAB);
      await focused('[data-alias]');
      await press(ENTER);
      await says('«cañera.example» ha quedado vinculada.');
      await focused('[data-notice]');
      await says('Vinculada');
      await shot('05-vinculada');
      const sent = (await calls()).filter((c) => c.type !== 'manager_cancel');
      assert.deepEqual(sent.map((c) => [c.type, c.site ?? c.alias]), [['manager_select', 'xn--caera-pta.example'], ['manager_link', 'cañera.example']]);
      assert.doesNotMatch(JSON.stringify(sent), /PRIVADO|token/, 'la ruta pegada no sale de la casilla');
    });

    await t.test('desvincular pide confirmación, dice que 1Password sigue igual y se maneja con teclado', async () => {
      await open('?links');
      await says('Compras');
      await says('xn--caera-pta.example');
      await run(`document.querySelector('[data-unlink=L1]').focus()`);
      await press(ENTER);
      await focused('[data-confirm]');
      await says('En 1Password no se borra nada.');
      await shot('06-desvincular');
      await press(ESCAPE);
      await focused('[data-unlink=L1]');
      assert.equal((await calls()).some((c) => c.type === 'manager_unlink'), false);
      await press(ENTER);
      await focused('[data-confirm]');
      await press(ENTER);
      await says('«Compras» ya no está vinculada. En 1Password sigue igual.');
      await focused('[data-notice]');
      await run(`window.__vault.script('manager_unlink', { state: 'unavailable' }); document.querySelector('[data-unlink=L2]').click()`);
      await click('Sí, desvincular');
      await says('No consta que «Fontanería» se haya desvinculado');
    });

    await t.test('varias cuentas y títulos iguales', async () => {
      await open();
      await run(`const v = window.__vault;
        const sameName = { account_name: 'Trabajo' };
        v.script('manager_select', { state: 'choices', skipped: 2, items: [
          v.item('Portal', sameName), v.item('Portal', sameName),
          v.item('Portal de la empresa', { ...sameName, account_id: 'b'.repeat(22) + 'aaaa' })
        ] })`);
      await search();
      await says('Elige la cuenta y la entrada');
      await says('Cuenta 1 (…aaaa)');
      await says('Cuenta 2 (…aaaa)');
      await says('etiqueta temporal');
      await says('El vínculo conserva los identificadores');
      await click('Vincular');
      await says('Elige primero la cuenta.');
      await focused('[name=manager-account]');
      await press(SPACE);
      await says('Caja fuerte');
      assert.equal(await run(`return [...document.querySelectorAll('[name=manager-entry]')].some((e) => e.checked)`), false, 'con dos iguales no se elige por ella');
      await says('Hay 2 entradas más que no se enseñan');
      await shot('07-dos-cuentas');
      await press(DOWN);
      await until(() => run(`return document.querySelectorAll('[name=manager-entry]').length === 1 && document.querySelector('[name=manager-entry]').checked`));
      await says('Portal de la empresa');
      await type('[data-alias]', 'Trabajo');
      await click('Vincular');
      await says('«Trabajo» ha quedado vinculada.');
    });

    await t.test('cancelar mientras 1Password pregunta no deja nada', async () => {
      await open();
      await run(`window.__vault.script('manager_select', 'hold')`);
      await search();
      await says('Buscando en 1Password');
      await press(ESCAPE);
      await focused('[data-site]');
      assert.equal((await calls()).at(-1).type, 'manager_cancel');
      // Al vincular: cancelado antes de escribir.
      await run(`window.__vault.script('manager_link', 'hold', 'hold')`);
      await click('Buscar en 1Password');
      await click('Vincular');
      await says('Vinculando');
      await click('Cancelar');
      await says('Cancelado. No se ha guardado nada.');
      // Y cuando ya estaba escrito: se quita.
      await run(`window.__vault.late({ written: true })`);
      await search();
      await click('Vincular');
      await says('Vinculando');
      await click('Cancelar');
      await says('Cancelado. No se ha guardado nada.');
      assert.deepEqual(await run(`return window.__vault.links()`), []);
      // Salir de la Bóveda es cancelar.
      await run(`window.__vault.late(); window.__vault.script('manager_select', 'hold')`);
      await search();
      await says('Buscando en 1Password');
      await forget();
      await run(`window.__vault.leave()`);
      assert.deepEqual((await calls()).map((c) => c.type), ['manager_cancel']);
      await forget();
      await run(`window.__vault.enter(); window.dispatchEvent(new Event('pagehide'))`);
      assert.deepEqual((await calls()).map((c) => c.type), ['manager_cancel', 'manager_cancel'], 'al entrar y al irse la página');
    });

    await t.test('una entrada ya vinculada no cambia, y cancelar no la quita', async () => {
      await open('?links');
      const relink = async () => { await click('Vincular otra entrada'); await type('[data-site]', 'tienda.example'); await click('Buscar en 1Password'); await click('Vincular'); };
      await relink();
      await says('ya estaba vinculada como «Compras». No ha cambiado nada.');
      await run(`window.__vault.script('manager_link', 'hold'); window.__vault.late({ written: true })`);
      await relink();
      await says('Vinculando');
      await click('Cancelar');
      await says('Cancelado. Esa entrada ya estaba vinculada como «Compras» y no ha cambiado nada.');
      assert.equal((await run(`return window.__vault.links()`)).length, 2);
      assert.equal((await calls()).some((c) => c.type === 'manager_unlink'), false);
    });

    await t.test('con la lista atrasada, cancelar no borra un vínculo que hizo otra conexión', async () => {
      const unlinks = async () => (await calls()).filter((c) => c.type === 'manager_unlink').length;
      const cancelLink = async (how: string) => {
        await run(`window.__vault.script('manager_link', 'hold'); window.__vault.late(${how})`);
        await click('Buscar en 1Password');
        await click('Vincular');
        await says('Vinculando');
        await click('Cancelar');
      };
      for (const how of ['{ written: true }', '{ written: true, lost: true }', '{ lost: true }']) {
        // Mismo nombre y misma web que se van a pedir, creado después de cargar la lista.
        await open();
        await click('Conectar 1Password');
        await run(`window.__vault.elsewhere('portal.example', 'portal.example')`);
        await type('[data-site]', 'portal.example');
        await cancelLink(how);
        await says(how.includes('lost') ? 'Puede que haya quedado vinculada. Revísalo en la lista.' : 'ya estaba vinculada como «portal.example»');
        assert.doesNotMatch(await text(), /No se ha guardado nada/);
        await says('Vinculada');
        assert.deepEqual([await unlinks(), (await run(`return window.__vault.links()`)).length], [0, 1], how);
      }
      await shot('09-cancelado-con-duda');
      // Sin respuesta no se borra ni lo propio: se enseña.
      await open();
      await click('Conectar 1Password');
      await type('[data-site]', 'portal.example');
      await cancelLink('{ written: true, lost: true }');
      await says('Puede que haya quedado vinculada. Revísalo en la lista.');
      await says('Vinculada');
      assert.equal(await unlinks(), 0);
      // Sin cancelar, tampoco se dice que se acaba de vincular.
      await open();
      await click('Conectar 1Password');
      await run(`window.__vault.elsewhere('portal.example', 'De antes')`);
      await type('[data-site]', 'portal.example');
      await click('Buscar en 1Password');
      await click('Vincular');
      await says('Esa entrada ya estaba vinculada como «De antes».');
    });

    await t.test('una lista que llega tarde no pisa la última', async () => {
      await open();
      await run(`const v = window.__vault; v.leave(); v.script('manager_list', 'hold'); v.enter()`);
      await run(`const v = window.__vault; v.elsewhere('portal.example', 'La nueva'); v.connection('disconnected')`);
      await says('Sin conexión con omaBOT');
      await run(`window.__vault.connection('connected')`);
      await says('La nueva');
      await run(`window.__vault.releaseLists(); return new Promise((r) => setTimeout(() => r(true), 60))`);
      await says('La nueva');
      await says('Vincular otra entrada');
    });

    await t.test('pulsar dos veces «Volver a intentarlo» hace una sola búsqueda', async () => {
      await open();
      await run(`window.__vault.script('manager_select', { fail: 'busy' })`);
      await search();
      await says('Ya hay otra búsqueda en marcha');
      await forget();
      await run(`const b = [...document.querySelectorAll('.manager button')].find((b) => b.textContent.trim() === 'Volver a intentarlo'); b.click(); b.click()`);
      await says('Se ha encontrado una entrada');
      assert.deepEqual((await calls()).map((c) => c.type), ['manager_cancel', 'manager_select']);
    });

    await t.test('el doble rechaza lo mismo que el daemon', async () => {
      await open();
      const linkWith = (before: string, choice = 'items[0].choice', alias = 'Casa') => run(`return (async () => { const v = window.__vault;
        const { items } = await v.ask({ type: 'manager_select', site: 'portal.example' }); ${before};
        return (await v.ask({ type: 'manager_link', choice: ${choice}, alias: ${JSON.stringify(alias)} })).state; })()`);
      for (const [name, state] of [
        ['inventada', await linkWith('', `'inventada'`)],
        ['caducada', await linkWith('v.expire()')],
        ['cancelada', await linkWith(`await v.ask({ type: 'manager_cancel' })`)],
        ['de otra búsqueda', await linkWith(`await v.ask({ type: 'manager_select', site: 'portal.example' })`)],
        ['nombre vacío', await linkWith('', undefined, '  ')],
        ['nombre largo', await linkWith('', undefined, 'x'.repeat(161))],
        ['nombre con oculto', await linkWith('', undefined, 'Ca\u202esa')],
        ['nombre con tabulador', await linkWith('', undefined, 'a\tb')],
        ['nombre op://', await linkWith('', undefined, 'op://a/b')],
      ]) assert.equal(state, 'invalid_selection', name);
      assert.deepEqual(await run(`return window.__vault.links()`), []);
      assert.equal(await linkWith(''), 'linked');
      assert.equal(await linkWith(`await v.ask({ type: 'manager_link', choice: items[0].choice, alias: 'Casa' })`), 'invalid_selection', 'usada');
      assert.equal(await linkWith('', undefined, 'Otro nombre'), 'linked');
      assert.deepEqual(await run(`return window.__vault.links().map((l) => l.alias)`), ['Casa'], 'repetir devuelve la que había');
    });

    await t.test('cada problema dice qué hacer y tiene salida', async () => {
      const cases: [string, string, RegExp, string][] = [
        ['unavailable', `{ state: 'locked' }`, /abierto y desbloqueado/, 'Volver a intentarlo'],
        ['unavailable', `{ state: 'unavailable' }`, /abierto y desbloqueado[^]*integración con «1Password CLI» esté activada/, 'Volver a intentarlo'],
        ['unavailable', `{ fail: 'unknown' }`, /abierto y desbloqueado/, 'Volver a intentarlo'],
        ['unavailable', `{ state: 'estado_futuro' }`, /1Password no está disponible/, 'Volver a intentarlo'],
        ['missing', `{ fail: 'not_installed' }`, /Falta instalar «1Password CLI»[^]*1password-cli/, 'Volver a intentarlo'],
        ['busy', `{ fail: 'busy' }`, /Ya hay otra búsqueda en marcha/, 'Volver a intentarlo'],
        ['timeout', `{ state: 'timeout' }`, /no ha contestado a tiempo/, 'Volver a intentarlo'],
        ['offline', `{ fail: 'timeout' }`, /perdido la conexión con omaBOT/, 'Volver a intentarlo'],
        ['ambiguous', `{ state: 'ambiguous' }`, /Revisa el listado en 1Password/, 'Volver a intentarlo'],
        ['changed', `{ state: 'invalid_selection' }`, /volver a elegir/, 'Volver a intentarlo'],
        ['offline', `{ fail: 'offline' }`, /perdido la conexión/, 'Volver a intentarlo'],
        ['unsupported', `{ fail: 'unsupported' }`, /todavía no puede conectar 1Password/, 'Cerrar'],
        ['untitled', `{ state: 'choices', items: [], skipped: 3 }`, /no se pueden enseñar[^]*Entradas que no se enseñan: 3/, 'Volver a intentarlo'],
        ['none', `{ state: 'choices', items: [], skipped: 0 }`, /No hay ninguna entrada[^]*portal\.example/, 'Probar con «www.»'],
      ];
      for (const [kind, reply, expected, exit] of cases) {
        await open();
        await run(`window.__vault.script('manager_select', ${reply})`);
        await search();
        await focused('[data-problem]');
        assert.match(await text(), expected, kind);
        if (kind !== 'timeout') assert.doesNotMatch(await text(), /1Password no ha contestado a tiempo/);
        assert.equal(await run(`return document.querySelector('[data-kind]').dataset.kind`), kind);
        assert.doesNotMatch(await text(), /daemon|undefined|null|\[object/);
        await shot(`estado-${kind}`);
        await click(exit);
        await until(() => run(`return !document.querySelector('[data-kind]')`), `${kind}: salida`);
        if (kind === 'none') assert.deepEqual((await calls()).filter((c) => c.site).map((c) => c.site), ['portal.example', 'www.portal.example']);
      }
      // El doble aplica la misma demora a todas las confirmaciones.
      for (const [reply, expected, exit] of [
        ["{ state: 'revalidation_failed' }", 'abierto y desbloqueado', 'Volver a intentarlo'],
        ["{ state: 'unavailable' }", 'No se sabe si ha llegado a guardarse', 'Ver la lista'],
        ["{ state: 'timeout' }", '1Password no ha contestado a tiempo', 'Volver a intentarlo'],
        ["{ state: 'save_failed' }", 'No se ha podido guardar el vínculo', 'Volver a intentarlo'],
        ["{ state: 'write_unknown' }", 'No se sabe si ha llegado a guardarse', 'Ver la lista'],
        ["{ fail: 'timeout' }", 'No se sabe si ha llegado a guardarse', 'Ver la lista'],
      ]) {
        await open();
        await run(`window.__vault.script('manager_link', ${reply})`);
        await search();
        await click('Vincular');
        await says(expected);
        await focused('[data-problem]');
        if (exit === 'Ver la lista') {
          assert.equal(await run(`return document.querySelector('[data-kind] > p').innerText`),
            'Mira la lista antes de volver a intentarlo. Si la entrada aparece, está vinculada.');
        }
        await click(exit);
      }
      await open();
      await run(`window.__vault.script('manager_link', { fail: 'unknown' })`);
      await search();
      await click('Vincular');
      await says('No se sabe si ha llegado a guardarse');
      await click('Ver la lista');
      await says('Conectar 1Password');
      await run(`window.__vault.script('manager_list', { state: 'unavailable' }); window.__vault.connection('disconnected')`);
      await says('Sin conexión con omaBOT');
      await run(`window.__vault.connection('connected')`);
      await says('No se ha podido leer la lista');
      await click('Volver a intentarlo');
      await says('Conectar 1Password');
    });

    await t.test('sin capacidad, en Mac y en el navegador no se ofrece ni se pide nada', async () => {
      for (const [query, away, words] of [['?old', 'old', 'desde una carpeta distinta'], ['?host=mac', 'mac', 'En Mac todavía no'], ['?host=web', 'web', 'Desde el navegador no se puede']]) {
        await open(query);
        await says(words);
        assert.equal(await run(`return !!document.querySelector('[data-away="${away}"]') && !document.querySelector('.manager button')`), true);
        assert.deepEqual(await run(`return window.__vault.calls.map((c) => c.type)`), ['manager_cancel']);
        await shot(`estado-${away}`);
      }
    });

    await t.test('pasados casi dos minutos se vuelve a buscar sin perder lo puesto', async () => {
      await open();
      await run(`const real = window.setTimeout; window.setTimeout = (f, ms, ...a) => { if (ms === 110000) { window.__expire = f; return 0; } return real(f, ms, ...a); };
        const v = window.__vault, two = () => [v.item('Uno', { item_id: v.id('uno') }), v.item('Dos', { item_id: v.id('dos') })];
        v.script('manager_select', { state: 'choices', skipped: 0, items: two() }, { state: 'choices', skipped: 0, items: two() })`);
      await search();
      await says('Elige la entrada');
      await run(`document.querySelectorAll('[name=manager-entry]')[1].click()`);
      await type('[data-alias]', 'La segunda');
      await run(`window.__expire()`);
      await says('la búsqueda ha caducado');
      await shot('estado-caducada');
      await click('Buscar otra vez');
      await click('Vincular');
      await says('«La segunda» ha quedado vinculada.');
      assert.equal((await calls()).at(-1).choice, 'c4', 'la misma entrada, con su clave nueva');
    });

    await t.test('los textos ajenos son planos y no llegan a almacenamiento, registro, URL ni historial', async () => {
      await command('POST', '/se/log', { type: 'browser' });
      await open();
      const before = await run(`return history.length`);
      await run(`window.__logged = []; for (const k of ['log', 'info', 'warn', 'error', 'debug']) { const real = console[k]; console[k] = (...a) => { window.__logged.push(a.map(String).join(' ')); real(...a); }; }
        const v = window.__vault; v.script('manager_select', { state: 'choices', skipped: 0, items: [v.item('TESTIGO <img src=x onerror="window.__pwned=1"> \\u202eoculto', { account_id: v.id('TESTIGOCUENTA') }), v.item('TESTIGO dos', { account_id: v.id('OTROTESTIGO') })] })`);
      await search('testigo-web.example');
      await until(() => run(`document.querySelector('[name=manager-account]')?.click(); return !!document.querySelector('[name=manager-entry]')`));
      await says('⟦U+202E⟧');
      assert.equal(await run(`return document.querySelectorAll('.manager img').length + (window.__pwned ?? 0)`), 0);
      await shot('08-texto-ajeno');
      await type('[data-alias]', 'Testigo mío');
      await click('Vincular');
      await says('ha quedado vinculada');
      const kept = await run(`return Promise.all([caches.keys(), indexedDB.databases()]).then(([c, d]) => JSON.stringify([{ ...localStorage }, { ...sessionStorage }, document.cookie, c, d.map((x) => x.name), location.href, history.state, document.title, window.__logged]))`);
      assert.doesNotMatch(kept, /testigo/i);
      assert.equal(await run(`return history.length`), before);
      const log = await command('POST', '/se/log', { type: 'browser' });
      assert.doesNotMatch(JSON.stringify(log), /testigo/i);
      assert.doesNotMatch(await run(`return document.querySelector('.manager').innerHTML`), /TESTIGO/, 'al terminar no queda nada de lo encontrado en la página');
    });

    await t.test('480 px, pieles, tema claro, accesibilidad y sin movimiento', async () => {
      const axe = readFileSync(new URL('../node_modules/axe-core/axe.min.js', import.meta.url), 'utf8');
      await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
      const audit = async (label: string) => {
        assert.deepEqual(await run(`${axe}; return axe.run('.manager', { runOnly: ['wcag2a', 'wcag2aa'] }).then((r) => r.violations.map((v) => v.id + ': ' + v.nodes.map((n) => n.target + ' ' + n.failureSummary).join(' | ')))`), [], label);
        assert.equal(await run(`const p = document.querySelector('.page'); return p.scrollWidth <= p.clientWidth`), true, `${label}: cabe`);
        assert.deepEqual(await run(`return [...document.querySelectorAll('.manager button, .manager summary, .manager .options label')].filter((e) => e.offsetHeight < 32).map((e) => e.textContent)`), [], `${label}: tamaños`);
        assert.equal(await run(`return document.getAnimations().filter((a) => a.playState === 'running').length`), 0, `${label}: quieto`);
      };
      for (const skin of ['noche', 'grafito', 'calido', 'claro']) {
        for (const width of [1100, 480]) {
          await cdp('Emulation.setDeviceMetricsOverride', { width, height: 900, deviceScaleFactor: 1, mobile: false });
          await open(`?links&skin=${skin}`);
          await says('Compras');
          await audit(`${skin} ${width} lista`);
          await shot(`${skin}-${width}-lista`);
          await run(`const v = window.__vault; v.script('manager_select', 'hold', { state: 'unavailable' })`);
          await click('Vincular otra entrada');
          await type('[data-site]', 'cañera.example');
          await click('Buscar en 1Password');
          await says('Buscando');
          await audit(`${skin} ${width} buscando`);
          await run(`const v = window.__vault; v.release({ state: 'choices', skipped: 1, items: [v.item('Portal'), v.item('Portal'), v.item('Un título larguísimo sin espacios ' + 'x'.repeat(90), { account_id: v.id('zk7') })] })`);
          await says('Elige la cuenta');
          await run(`document.querySelector('[name=manager-account]').click()`);
          await says('Caja fuerte');
          await audit(`${skin} ${width} elegir`);
          await shot(`${skin}-${width}-elegir`);
          await click('Cancelar');
          await click('Vincular otra entrada');
          await type('[data-site]', 'portal.example');
          await click('Buscar en 1Password');
          await says('abierto y desbloqueado');
          await run(`document.querySelector('.manager details').open = true`);
          await audit(`${skin} ${width} no disponible`);
          await shot(`${skin}-${width}-no-disponible`);
        }
      }
    });
  } finally {
    if (session && driver?.exitCode === null) await fetch(`${base}/session/${session}`, { method: 'DELETE' }).catch(() => {});
    driver?.kill('SIGTERM');
    await vite.close();
  }

  async function until(probe: () => Promise<unknown>, what = ''): Promise<void> {
    const deadline = Date.now() + 10_000;
    let last: unknown;
    while (Date.now() < deadline) {
      if (driver && driver.exitCode !== null) throw new Error(`ChromeDriver terminó (${driver.exitCode})`);
      try { if (await probe()) return; } catch (error) { last = error; }
      await new Promise((resolve) => setTimeout(resolve, 40));
    }
    throw new Error(`Se agotó la espera: ${what}${last ? ` (${last})` : ''}`);
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const { port } = server.address() as { port: number };
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return port;
}
