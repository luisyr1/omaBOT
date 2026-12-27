// Traer un agente (#1604) con el componente real y un puente falso, sin carpetas, daemon ni red.
// Con OMABOT_SHOTS=<carpeta> guarda capturas a 1100 y 480 px.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { createServer as createNetServer } from 'node:net';
import { join } from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('AgentImport: enseña antes de crear, respeta lo elegido y se puede deshacer', { timeout: 150_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0 || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let session: string | undefined;
  let driverPort = 0;
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'EPERM') { t.skip('El entorno bloquea el puerto local que necesita la prueba'); return; }
      throw error;
    }
    const appPort = (vite.httpServer?.address() as { port: number }).port;
    driverPort = await freePort();
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, headers: { 'content-type': 'application/json' }, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } });
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=1100,900'] } } } })).sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const run = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const says = (words: string) => until(() => run(`return document.body.innerText.includes(${JSON.stringify(words)})`), words);
    const press = (name: string) => run(`const b = [...document.querySelectorAll('button')].find(b => b.textContent.trim() === ${JSON.stringify(name)}); if (!b) throw new Error('falta el botón'); b.focus(); b.click()`);
    const open = async (query = '') => {
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/agent-import.html${query}` });
      await until(() => run('return !!window.__import && !!document.querySelector("h1")'));
    };
    const calls = (cmd: string) => run(`return window.__import.calls.filter(c => c.cmd === ${JSON.stringify(cmd)}).map(c => c.args)`);
    const shots = process.env.OMABOT_SHOTS;
    const shot = async (name: string) => {
      for (const width of [1100, 480]) {
        await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 900, deviceScaleFactor: 1, mobile: false } });
        await run('document.activeElement?.blur?.(); return new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))');
        const spill = await run('return [...document.querySelectorAll(".page *")].filter(e => !e.closest("pre, .sr-only") && e.getBoundingClientRect().right > innerWidth + 1).map(e => e.tagName + "." + e.className)');
        assert.deepEqual(spill, [], `${name} cabe en ${width} px`);
        if (!shots) continue;
        mkdirSync(shots, { recursive: true });
        // Alto entero, para ver toda la pantalla de una vez.
        const height = Math.max(900, await run('return document.querySelector(".page").scrollHeight'));
        await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height, deviceScaleFactor: 1, mobile: false } });
        await new Promise((resolve) => setTimeout(resolve, 350));
        writeFileSync(join(shots, `${name}-${width}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
      }
      await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.clearDeviceMetricsOverride', params: {} });
    };

    // Al entrar solo se mira si están las carpetas.
    await open();
    await says('No está en su sitio habitual.');
    assert.deepEqual(await run('return window.__import.calls.map(c => c.cmd)'), ['agents_detect']);
    await shot('1-buscar');

    // Cancelar una lectura: lo que llegue tarde no cuenta.
    await run('window.__import.next.agents_read = "hold"');
    await press('Mirar qué trae');
    await says('Leyendo la carpeta');
    await press('Cancelar');
    assert.equal((await calls('agents_cancel')).length, 1, 'cancelar para también la lectura');
    await run('window.__import.release()');
    await says('Está en otra carpeta');
    assert.equal(await run('return document.body.innerText.includes("Esto es lo que trae")'), false);

    // Un fallo se cuenta y se puede repetir.
    await run('window.__import.next.agents_read = "Esa carpeta no existe."');
    await press('Mirar qué trae');
    await says('Esa carpeta no existe.');
    await press('Mirar qué trae');
    await says('Esto es lo que trae');
    const body: string = await run('return document.body.innerText');
    const oversized = await run(`return [...document.querySelectorAll('.skills li')].find(row => row.textContent.includes('ocupa demasiado'))?.querySelector('strong')?.innerText`);
    assert.equal(oversized, 'Sin nombre');
    for (const words of ['Fichero 1', 'Fichero 2', 'Se ha ocultado todo el contenido', 'Entran apagadas', 'empieza sin ningún permiso',
      'No se puede traer: un fichero o su nombre podría contener una clave', 'Ya la tienes igual', '2 entradas omitidas', 'nombran ficheros que aquí no hay', 'Sin permisos.']) {
      assert.ok(body.includes(words), `falta «${words}»`);
    }
    const notes = 'section[aria-label="Memoria"] .notes input';
    assert.deepEqual(await run(`return [...document.querySelectorAll('${notes}')].map(i => [i.checked, i.disabled])`),
      [[true, false], [true, false], [true, false], [false, true], [false, false], [false, false]], 'la nota parada no se puede marcar y el diario entra sin marcar');
    await press('Marcar todas');
    assert.deepEqual(await run('return [...document.querySelectorAll("[data-protected]")].map(i => i.checked)'), [false], 'solo lo dudoso se puede confirmar y nunca en bloque');
    await shot('2-revisar');
    assert.deepEqual(await calls('agents_create'), [], 'mirar no crea nada');

    // Con un nombre que ya existe no se envía; se explica y se lleva el foco allí.
    const name = (value: string) => run(`const i = document.querySelector('[data-field=name]'); i.value = ${JSON.stringify(value)}; i.dispatchEvent(new Event('input', { bubbles: true }))`);
    await name('coordi');
    await press('Crear el bot');
    await says('Ya hay un bot que se llama «coordi»');
    assert.equal(await run('return document.activeElement?.dataset.field'), 'name');
    assert.deepEqual(await calls('agents_create'), []);

    await name('Lola');
    await run(`document.querySelectorAll('${notes}')[0].click(); const t = document.querySelectorAll('section[aria-label="Memoria"] textarea')[1]; t.value = 'El horno llega el 14.'; t.dispatchEvent(new Event('input', { bubbles: true }))`);
    await run('window.__import.next.agents_create = "La nota 1: parece llevar una clave. Quítala y vuelve a intentarlo."');
    await press('Crear el bot');
    await says('La nota 1: parece llevar una clave');
    assert.equal(await run(`return document.querySelectorAll('section[aria-label="Memoria"] textarea')[1].value`), 'El horno llega el 14.', 'un rechazo no pierde lo corregido');
    // Algo dudoso escrito a mano: no se crea hasta que se marca.
    await run(`const t = document.querySelectorAll('section[aria-label="Memoria"] textarea')[2]; t.value = 'La alarma, PIN 4821'; t.dispatchEvent(new Event('input', { bubbles: true })); document.querySelector('[data-protected]').click()`);
    await press('Crear el bot');
    await says('los hemos desmarcado');
    assert.equal(await run(`return document.querySelectorAll('${notes}')[2].checked`), false);
    await run(`document.querySelectorAll('${notes}')[2].click()`);
    await press('Crear el bot');
    await says('Lola ya está en tu equipo');
    const sent = (await calls('agents_create')).at(-1);
    assert.deepEqual(sent.agent.notes, ['El horno llega el 14.', 'La alarma, PIN 4821']);
    assert.deepEqual(sent.agent.confirmed, ['note:1']);
    assert.deepEqual(sent.selected, [1]);
    assert.deepEqual(sent.skills.map((s: any) => s.name), ['resumen-semanal']);
    assert.deepEqual(Object.keys(sent.agent).sort(), ['about', 'again', 'confirmed', 'instructions', 'name', 'notes', 'origin', 'soul'], 'no viajan permisos');
    assert.equal(sent.agent.origin, 'a'.repeat(64));
    assert.ok(!JSON.stringify(sent).includes('/casa/'));
    await shot('3-hecho');

    // Deshacer pide confirmación.
    await press('Deshacer');
    assert.deepEqual(await calls('agents_undo'), []);
    await press('Sí, quitar lo que se ha creado');
    await says('Ya no están: Lola, resumen-semanal.');
    assert.deepEqual(await calls('agents_undo'), [{ importId: 'traido-2' }]);

    // Varios agentes, y uno que ya se trajo.
    await open('?varios&repetido');
    await press('Mirar qué trae');
    await says('¿A quién quieres traer?');
    await shot('4-varios');
    await run('document.querySelector(".person").click()');
    await says('Ya trajiste este agente');
    await says('El bot ya no está, pero sigue su habilidad resumen-viejo');
    await press('Crear el bot');
    await says('Márcalo si quieres otra copia.');
    assert.deepEqual(await calls('agents_create'), []);
    await shot('5-repetido');
    // Volver a la lista no pierde lo corregido, y el pie no tapa lo que recibe el foco.
    await name('Lola Dos');
    await press('Volver');
    await says('¿A quién quieres traer?');
    await run('document.querySelector(".person").click()');
    await says('Una era común a todos tus agentes');
    assert.equal(await run('return document.querySelector("[data-field=name]").value'), 'Lola Dos');
    await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width: 480, height: 700, deviceScaleFactor: 1, mobile: false } });
    const covered = await run(`const out = [];
      for (const e of document.querySelectorAll('fieldset input:enabled, fieldset textarea, fieldset summary')) {
        if (!e.checkVisibility()) continue;
        document.querySelector('.page').scrollTop = 0; e.focus();
        if (document.activeElement === e && e.getBoundingClientRect().top + 20 > document.querySelector('footer').getBoundingClientRect().top) out.push(e.tagName);
      }
      return out`);
    assert.deepEqual(covered, []);
    await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.clearDeviceMetricsOverride', params: {} });

    await open('?viejo');
    await says('todavía no sabe traer agentes');
    assert.equal(await run('return [...document.querySelectorAll("button")].length'), 0);
    if (shots) {
      for (const skin of ['grafito', 'calido', 'claro']) {
        await open(`?skin=${skin}`);
        await press('Mirar qué trae');
        await says('Esto es lo que trae');
        await shot(`2-revisar-${skin}`);
      }
    }
  } finally {
    if (session && driver?.exitCode === null) {
      try { await fetch(`http://127.0.0.1:${driverPort}/session/${session}`, { method: 'DELETE' }); } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const { port } = server.address() as { port: number };
  await new Promise<void>((resolve, reject) => server.close((error) => (error ? reject(error) : resolve())));
  return port;
}
async function until<T>(probe: () => Promise<T | false | null>, what = ''): Promise<T> {
  const deadline = Date.now() + 15_000;
  let last: unknown;
  while (Date.now() < deadline) {
    try { const result = await probe(); if (result !== false && result !== null) return result as T; } catch (error) { last = error; }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`Se agotó la espera de «${what}»${last ? `: ${last}` : ''}`);
}
