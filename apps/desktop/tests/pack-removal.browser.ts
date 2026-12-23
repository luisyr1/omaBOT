// Consulta de retirada de un paquete (#927) con el componente real y un puente fake, sin red ni daemon.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

test('ExamplePacks: enseña qué se quitaría y qué se conserva, con teclado y sin cambiar nada', { timeout: 120_000 }, async (t) => {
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
    const key = (value: string) => command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }] });
    const card = '[data-pack="morning"]';
    const ask = async (pack: string) => {
      await execute(`[...document.querySelectorAll('[data-pack="${pack}"] button')].find(b => b.textContent.trim() === 'Ver qué se quitaría').focus()`);
      await key('\uE007');
      await until(() => execute(`return !!document.querySelector('[data-pack="${pack}"] [data-removal]')`));
    };
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/pack-removal.html` });
    await until(() => execute(`return !!document.querySelector('${card}')`));
    await command('POST', '/window/rect', { width: 480, height: 900 });

    await ask('morning');
    await until(() => execute(`return document.activeElement === document.querySelector('${card} [data-removal]')`));
    const text: string = await execute(`return document.querySelector('${card} [data-removal]').innerText`);
    const [removed, kept] = text.split('Se conservaría');
    assert.match(removed, /Bot «Correo y agenda»[^]*Canal «#preparar-manana»/);
    assert.doesNotMatch(removed, /Resumen|Habilidad/);
    assert.match(kept, /Bot «Resumen»\s*Lo has cambiado desde que se instaló\./);
    assert.match(kept, /Habilidad «preparar-manana»\s*Lo usa otro paquete/);
    assert.match(kept, /Otro elemento del paquete ya no existe/);
    assert.match(kept, /No se ha quitado ni cambiado nada/);
    assert.doesNotMatch(text, /ref-interna|skill|channel/, 'no se enseñan identificadores ni nombres internos');
    assert.equal(await execute('return document.documentElement.scrollWidth <= document.documentElement.clientWidth'), true, 'cabe en 480 px');
    if (process.env.OMABOT_SHOT) {
      await execute(`document.querySelector('${card} [data-removal]').scrollIntoView({ block: 'center' })`);
      writeFileSync(process.env.OMABOT_SHOT, Buffer.from(await command('GET', '/screenshot'), 'base64'));
    }

    const other: string = await execute(`return [...document.querySelectorAll('[data-pack]')].map(e => e.dataset.pack).find(id => id !== 'morning')`);
    await ask(other);
    assert.match(await execute(`return document.querySelector('[data-pack="${other}"] [data-removal]').innerText`), /no consta como instalado/);
    assert.equal(await execute(`return document.querySelectorAll('[data-removal] [role=alert]').length`), 0, 'no estar instalado no es un error');
    assert.deepEqual(await execute('return window.__packRemovalTest.calls'), ['preview:morning', `preview:${other}`], 'consultar no cambia nada');
    const button = `document.querySelector('${card} [data-removal] button')`;
    assert.deepEqual(await execute(`const b = ${button}; return [b.textContent.trim(), b.classList.contains('danger'), b.classList.contains('primary')]`),
      ['Confirmar retirada de estos elementos', true, false], 'es una acción delicada, no la principal');
    const says = (words: string) => until(() => execute(`return !!document.querySelector('${card} [data-removal]')?.innerText.includes(${JSON.stringify(words)})`));

    // Rechazada por omabotd antes de empezar: no se ha tocado nada.
    await execute(`window.__packRemovalTest.fail({ kind: 'daemon', code: 'conflict', message: 'el estado del paquete ha cambiado' }); ${button}.click()`);
    await says('No se ha retirado nada.');
    // Enviada y sin respuesta: no se sabe, y se puede volver a mirar cuando haya conexión.
    await ask('morning');
    await says('Se quitaría');
    await execute(`window.__packRemovalTest.fail({ kind: 'transport', message: 'la conexión con omabotd se ha cerrado' }, true); window.__packRemovalTest.connected(false); window.__packRemovalTest.connected(true); ${button}.click()`);
    await says('No se sabe si se ha retirado');
    assert.doesNotMatch(await execute(`return document.querySelector('${card} [data-removal]').innerText`), /No se ha retirado nada|\[object/);
    if (process.env.OMABOT_SHOT) writeFileSync(process.env.OMABOT_SHOT.replace('.png', '-corte.png'), Buffer.from(await command('GET', '/screenshot'), 'base64'));
    await execute('window.__packRemovalTest.connected(false)');
    await until(() => execute(`return ${button}.disabled`));
    await execute('window.__packRemovalTest.connected(true)');
    await until(() => execute(`return !${button}.disabled`));
    // Si tampoco se puede mirar, sigue sin saberse.
    await execute(`window.__packRemovalTest.fail('omabotd no responde', true); ${button}.click()`);
    await says('sigue sin saberse');
    assert.equal(await execute(`return ${button}.textContent.trim()`), 'Volver a mirar');
    await execute(`${button}.click()`);
    await says('ya no consta como instalado');
    // Si no llegó a hacerse, se vuelve a ver qué se quitaría y se puede confirmar.
    await execute('window.__packRemovalTest.fail(undefined); window.__packRemovalTest.calls.length = 0');
    await ask('morning');
    await says('Se quitaría');

    await execute(`${button}.click()`);
    await says('Retirada confirmada');
    assert.deepEqual(await execute('return window.__packRemovalTest.calls'), ['preview:morning', 'remove:morning:vista-1'], 'la retirada solo se envía al confirmar y usa la vista previa mostrada');
  } finally {
    if (session && driver?.exitCode === null) {
      try { const port = driver.spawnargs.find((arg) => arg.startsWith('--port='))?.slice(7); if (port) await fetch(`http://127.0.0.1:${port}/session/${session}`, { method: 'DELETE' }); } catch { /* ChromeDriver se cierra a continuación. */ }
    }
    driver?.kill('SIGTERM');
    await vite.close();
  }
});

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
