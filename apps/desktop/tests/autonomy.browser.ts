// Encender, ver y apagar el modo Autónomo (#1765) con un puente falso.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { createServer as createNetServer } from 'node:net';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const SHOTS = process.env.OMABOT_SHOTS;

test('modo Autónomo: ficha y franja del chat', { timeout: 120_000 }, async (t) => {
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
    await until(async () => { try { return (await wd('GET', '/status')).ready; } catch { return false; } }, 'chromedriver');
    session = (await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': { args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=760,620'] } } } })).sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    const run = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const open = async (query = '') => {
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/autonomy.html${query}` });
      await until(() => run('return !!window.__autonomy && window.__autonomy.calls.length >= 2'), 'la página');
    };
    /** Lo que se ve, sin lo que es solo para lectores de pantalla. */
    const text = (id: string): Promise<string> => run(`const quiet = new Set([...document.querySelectorAll('#${id} .sr-only')].map((e) => e.innerText)); return document.getElementById('${id}').innerText.split('\\n').filter((line) => !quiet.has(line)).join('\\n').trim()`);
    const heard = (id: string): Promise<string> => run(`return document.querySelector('#${id} [role=status]').textContent.trim()`);
    const press = (value: string) => command('POST', '/actions', { actions: [{ type: 'key', id: 'k', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }] });
    const says = (id: string, words: string | RegExp) => until(async () => (typeof words === 'string' ? (await text(id)).includes(words) : words.test(await text(id))), `${id}: ${words}`);
    const click = (id: string, label: string) => until(() => run(`const b = [...document.querySelectorAll('#${id} button')].find((b) => b.innerText.trim().startsWith(${JSON.stringify(label)}) && b.ariaDisabled !== 'true'); b?.click(); return !!b`), label);
    const sent = (): Promise<any[]> => run(`return window.__autonomy.calls.filter((c) => c.type === 'set_autonomy')`);
    const shot = async (name: string) => {
      if (!SHOTS) return;
      mkdirSync(SHOTS, { recursive: true });
      writeFileSync(`${SHOTS}/${name}.png`, Buffer.from(await command('GET', '/screenshot'), 'base64'));
    };

    await t.test('se enciende con la contraseña del sistema y se apaga desde el chat', async () => {
      await open();
      await says('card', 'Apagado');
      assert.equal(await text('strip'), '');
      assert.match(await text('card'), /sin internet[^]*Te pregunta antes de publicar cada entrega/);
      await shot('1-apagado');
      await run(`window.__autonomy.next('hold')`);
      await click('card', 'Encender 8 horas');
      await says('card', 'Escríbela en la ventana que abre tu sistema');
      await run(`document.querySelector('#card button').click()`);
      await until(async () => (await sent()).length > 0, 'que lo pida');
      assert.equal((await sent()).length, 1, 'no se pide dos veces');
      await shot('2-esperando');
      await run('window.__autonomy.release()');
      await says('card', /Encendido hasta las \d\d:\d\d/);
      // Sin esperar a ninguna consulta: las dos vistas saben lo mismo.
      await says('strip', /Autónomo hasta las \d\d:\d\d.* Pixel puede trabajar en la carpeta de su tarea/);
      assert.match(await heard('strip'), /Pixel encendido hasta las/);
      await shot('3-encendido');
      await click('strip', 'Apagar');
      await until(async () => (await text('strip')) === '', 'que se vaya la franja');
      assert.match(await text('card'), /Apagado/);
      assert.deepEqual((await sent()).map((c) => c.on), [true, false]);
    });

    await t.test('si no se enciende dice por qué, y nunca que está apagado sin saberlo', async () => {
      await open();
      await run(`window.__autonomy.next({ state: 'refused', message: 'Has cerrado la petición de contraseña.' })`);
      await click('card', 'Encender 8 horas');
      await says('card', 'Has cerrado la petición de contraseña.');
      await says('card', 'Apagado');
      await open('?on');
      await run(`window.__autonomy.next({ fail: 'unknown' })`);
      await click('card', 'Apagar ahora');
      await says('card', 'No se ha podido confirmar que esté apagado');
      await says('card', 'Encendido hasta las');
      await run(`window.__autonomy.set({ state: 'on', until_ms: Date.now() - 1000 })`);
      await says('card', 'Apagado');
    });

    await t.test('una concesión previa no invalida el pase dudoso al caducar', async () => {
      await open('?on');
      await says('card', 'Encendido hasta las');
      // Simula un error de lectura del estado: el daemon responde off con su pase actual.
      await run('window.__autonomy.readOffOnce()');
      await says('card', 'Apagado');
      await run(`window.__autonomy.next({ fail: 'unknown' })`);
      await click('card', 'Encender 8 horas');
      await until(async () => (await sent()).length === 1, 'que registre el encendido sin respuesta');
      // Sigue visible la concesión previa; su observación no retira el pase pendiente.
      await says('card', 'Encendido hasta las');
      await run('window.__autonomy.expire()');
      await says('card', 'Sin confirmar');
      assert.match(await text('strip'), /Sin confirmar/);
    });

    await t.test('missing tras un encendido desconocido y reconexión conserva Sin confirmar', async () => {
      await open();
      await run(`window.__autonomy.next({ fail: 'unknown' })`);
      await click('card', 'Encender 8 horas');
      await until(async () => (await sent()).length === 1, 'que registre el encendido sin respuesta');
      await says('card', 'Sin confirmar');
      await run(`window.__autonomy.connection('disconnected'); window.__autonomy.unavailable(true); window.__autonomy.connection('connected')`);
      await says('card', 'Sin confirmar');
      assert.match(await text('strip'), /Sin confirmar/);
      assert.match(await text('card'), /Apagar ahora/);
    });

    await t.test('una consulta de antes no pisa un cambio', async () => {
      for (const on of [true, false]) {
        await open(on ? '' : '?on');
        await run(`window.__autonomy.slow(true); window.dispatchEvent(new Event('focus')); window.__autonomy.slow(false)`);
        await click('card', on ? 'Encender 8 horas' : 'Apagar ahora');
        const right = on ? 'Encendido hasta las' : 'Apagado';
        await says('card', right);
        await run('window.__autonomy.answer()');
        await new Promise((resolve) => setTimeout(resolve, 150));
        await says('card', right);
        assert.equal((await text('strip')) !== '', on);
      }
    });

    await t.test('tras un corte con un encendido pendiente se puede apagar, y apagado es apagado', async () => {
      // `later`: ni siquiera ha llegado al servicio cuando se apaga.
      await open();
      await run(`window.__autonomy.next('later')`);
      await click('card', 'Encender 8 horas');
      await says('card', 'Esperando tu contraseña');
      await until(async () => (await sent()).length === 1, 'que lo pida');
      await run(`window.__autonomy.connection('disconnected')`);
      await says('card', 'Sin confirmar');
      await run(`window.__autonomy.connection('connected')`);
      // Consta apagado, pero la ventana de la contraseña puede seguir abierta.
      await new Promise((resolve) => setTimeout(resolve, 150));
      await says('strip', 'Sin confirmar. No se sabe si Pixel está en modo Autónomo');
      await click('card', 'Apagar ahora');
      await says('card', 'Apagado');
      await run('window.__autonomy.release()');
      await new Promise((resolve) => setTimeout(resolve, 150));
      await says('card', 'Apagado');
      assert.equal(await text('strip'), '');
      assert.deepEqual((await sent()).map((c) => c.on), [true, false]);
      // Y se puede volver a encender.
      await click('card', 'Encender 8 horas');
      await says('card', 'Encendido hasta las');
    });

    await t.test('tras un corte, un encendido que acaba bien se enseña al saberlo', async () => {
      await open();
      await run(`window.__autonomy.next('later')`);
      await click('card', 'Encender 8 horas');
      await until(async () => (await sent()).length === 1, 'que lo pida');
      await run(`window.__autonomy.connection('disconnected')`);
      await says('card', 'Sin confirmar');
      await run(`window.__autonomy.connection('connected')`);
      await new Promise((resolve) => setTimeout(resolve, 150));
      await says('card', 'Sin confirmar');
      await run('window.__autonomy.release()');
      await says('card', 'Encendido hasta las');
      await says('strip', 'Autónomo hasta las');
    });

    await t.test('si se pierde la respuesta a un encendido no se da por apagado, aunque conste así', async () => {
      const settle = () => new Promise((resolve) => setTimeout(resolve, 150));
      for (const cut of [false, true]) {
        for (const off of [false, true]) {
          await open();
          await run(`window.__autonomy.next('adrift')`);
          await click('card', 'Encender 8 horas');
          await until(async () => (await sent()).length === 1, 'que lo pida');
          if (cut) {
            await run(`window.__autonomy.connection('disconnected')`);
            await says('card', 'Sin confirmar');
            await run(`window.__autonomy.connection('connected')`);
          }
          await run('window.__autonomy.release()');
          await settle();
          // El servicio contesta «apagado», pero aún puede encenderse.
          await run(`window.dispatchEvent(new Event('focus'))`);
          await settle();
          await says('card', 'Sin confirmar');
          assert.doesNotMatch(await text('card'), /Encender 8 horas|Apagado/);
          if (off) {
            await click('strip', 'Apagar');
            await says('card', 'Apagado');
          }
          // Llega ahora.
          await run(`window.__autonomy.release()`);
          await settle();
          await run(`window.dispatchEvent(new Event('focus'))`);
          await says('card', off ? 'Apagado' : 'Encendido hasta las');
          await settle();
          assert.equal((await text('strip')) === '', off);
        }
      }
    });

    await t.test('un «apagado» posterior a la petición dudosa es definitivo', async () => {
      const settle = () => new Promise((resolve) => setTimeout(resolve, 150));
      const focus = () => run(`window.dispatchEvent(new Event('focus'))`);
      // La respuesta se pierde después de haberlo apagado.
      await open();
      await run(`window.__autonomy.next('adrift')`);
      await click('card', 'Encender 8 horas');
      await until(async () => (await sent()).length === 1, 'que lo pida');
      await run(`window.__autonomy.connection('disconnected')`);
      await says('card', 'Sin confirmar');
      await run(`window.__autonomy.connection('connected')`);
      await click('card', 'Apagar ahora');
      await says('card', 'Apagado');
      for (let i = 0; i < 2; i += 1) {
        await run('window.__autonomy.release()');
        await settle();
        await focus();
        await settle();
        await says('card', 'Apagado');
        assert.equal(await text('strip'), '');
      }
      // Otra ventana lo había encendido, y eso caduca con la petición aún perdida.
      await open();
      await run(`window.__autonomy.onElsewhere(); window.__autonomy.next('adrift')`);
      await click('card', 'Encender 8 horas');
      await until(async () => (await sent()).length === 1, 'que lo pida');
      await run('window.__autonomy.release()');
      await says('card', 'Encendido hasta las');
      await run(`window.__autonomy.set({ state: 'off' })`);
      await says('card', 'Apagado');
      await run('window.__autonomy.release()');
      await settle();
      await focus();
      await settle();
      await says('card', 'Apagado');
    });

    await t.test('con dos encendidos sin respuesta, la del primero no tapa al segundo', async () => {
      const settle = () => new Promise((resolve) => setTimeout(resolve, 150));
      const ask = async (name: string, times: number) => {
        await run(`window.__autonomy.next('adrift')`);
        await click('card', 'Encender 8 horas');
        await until(async () => (await sent()).filter((c) => c.on).length === times, 'que lo pida');
        await run(`window.${name} = window.__autonomy.waiting(); window.__autonomy.connection('disconnected')`);
        await says('card', 'Sin confirmar');
      };
      await open();
      await ask('__first', 1);
      await run(`window.__autonomy.connection('connected')`);
      await click('card', 'Apagar ahora');
      await says('card', 'Apagado');
      await ask('__second', 2);
      await run('window.__first()');
      await settle();
      await run(`window.__autonomy.connection('connected')`);
      await settle();
      await says('card', 'Sin confirmar');
      // Se pierde también la segunda, y después llega.
      await run('window.__second()');
      await settle();
      await says('card', 'Sin confirmar');
      await run('window.__autonomy.release()');
      await run(`window.dispatchEvent(new Event('focus'))`);
      await says('card', 'Encendido hasta las');
      assert.deepEqual((await sent()).map((c) => c.pass), ['0', undefined, '1']);
    });

    await t.test('se enciende con lo que se veía al pulsar: si otro lo apaga después, no vale', async () => {
      await open();
      await says('card', 'Apagado');
      await run('window.__autonomy.offElsewhere()');
      await click('card', 'Encender 8 horas');
      await says('card', 'Algo ha cambiado.');
      await says('card', 'Apagado');
      assert.deepEqual((await sent()).map((c) => c.pass), ['0']);
      // Ya se ha vuelto a mirar: ahora sí.
      await click('card', 'Encender 8 horas');
      await says('card', 'Encendido hasta las');
    });

    await t.test('sin conexión o si falla la consulta, la franja sigue y no dice que esté apagado', async () => {
      await open('?on');
      await says('strip', 'Autónomo hasta las');
      await run(`window.__autonomy.connection('disconnected')`);
      await says('strip', 'Sin confirmar. Pixel estaba en modo Autónomo');
      await says('card', 'Sin confirmar');
      assert.match(await heard('strip'), /No se sabe si Pixel sigue/);
      await shot('4-sin-confirmar');
      await run(`window.__autonomy.failQuery('offline'); window.__autonomy.connection('connected')`);
      await new Promise((resolve) => setTimeout(resolve, 150));
      await says('strip', 'Sin confirmar');
      await click('strip', 'Apagar');
      await until(async () => (await text('strip')) === '', 'que se vaya la franja');
      await says('card', 'Apagado');
    });

    await t.test('un cambio que contesta tras un corte no vale: se vuelve a mirar', async () => {
      await open('?on');
      await says('strip', 'Autónomo hasta las');
      await run(`window.__autonomy.next('hold')`);
      await click('card', 'Apagar ahora');
      await says('card', 'Apagando…');
      // Se corta, alguien lo vuelve a encender, y entonces llega el «apagado» de antes.
      await run(`window.__autonomy.connection('disconnected'); window.__autonomy.set({ state: 'on', until_ms: Date.now() + 3600000 }); window.__autonomy.release()`);
      await until(async () => !(await text('card')).includes('Apagando…'), 'que acabe');
      await says('strip', 'Sin confirmar');
      assert.doesNotMatch(await text('card'), /Apagado/);
      await run(`window.__autonomy.connection('connected')`);
      await says('strip', 'Autónomo hasta las');
      // Y si la respuesta llega ya reconectado, también se mira de nuevo.
      await run(`window.__autonomy.next('hold')`);
      await click('card', 'Apagar ahora');
      await says('card', 'Apagando…');
      await run(`window.__autonomy.connection('disconnected')`);
      await says('card', 'Sin confirmar');
      await run(`window.__autonomy.connection('connected'); window.__autonomy.set({ state: 'on', until_ms: Date.now() + 3600000 }); window.__autonomy.release()`);
      await says('strip', 'Autónomo hasta las');
      await says('card', 'Encendido hasta las');
    });

    await t.test('si puede estar encendido sin saberlo, se dice y se puede apagar', async () => {
      await open();
      await run(`window.__autonomy.next('lost')`);
      await click('card', 'Encender 8 horas');
      await says('strip', 'Sin confirmar. No se sabe si Pixel está en modo Autónomo');
      await says('card', 'No se sabe si ha llegado a encenderse');
      assert.doesNotMatch(await text('card'), /Encender 8 horas|Apagado/);
      await click('strip', 'Apagar');
      await until(async () => (await text('strip')) === '', 'que se vaya la franja');
      await says('card', 'Apagado');
    });

    await t.test('constaba apagado, se enciende durante un corte y al volver falla la consulta', async () => {
      await open();
      await says('card', 'Apagado');
      await run(`window.__autonomy.connection('disconnected'); window.__autonomy.set({ state: 'on', until_ms: Date.now() + 3600000 }); window.__autonomy.failQuery('unknown')`);
      await says('card', 'Sin confirmar');
      await run(`window.__autonomy.connection('connected')`);
      await says('strip', 'Sin confirmar. No se sabe si Pixel está en modo Autónomo');
      await new Promise((resolve) => setTimeout(resolve, 150));
      await says('strip', 'Sin confirmar');
      await click('strip', 'Apagar');
      await until(async () => (await text('strip')) === '', 'que se vaya la franja');
      assert.deepEqual((await sent()).map((c) => c.on), [false]);
    });

    await t.test('cada bot tiene lo suyo aunque se cambie con algo pendiente', async () => {
      await open();
      await run(`window.__autonomy.next('hold')`);
      await click('card', 'Encender 8 horas');
      await says('card', 'Esperando tu contraseña');
      await run(`window.__autonomy.set({ state: 'off' }); window.__autonomy.bot('b2', 'Trama')`);
      await says('card', 'Encender 8 horas');
      await run('window.__autonomy.release()');
      await new Promise((resolve) => setTimeout(resolve, 150));
      await says('card', 'Apagado');
      assert.equal(await text('strip'), '');
    });

    await t.test('con teclado no se pierde el foco', async () => {
      await open();
      const focused = (): Promise<string> => run(`const e = document.activeElement; return e.closest('#card') ? 'card ' + e.innerText.trim() : e.closest('#strip') ? 'strip ' + e.tagName : e.tagName`);
      await run(`document.querySelector('#card button').focus()`);
      await press('\uE007');
      await until(async () => (await focused()) === 'card Apagar ahora', 'el foco en el mismo botón');
      await run(`document.querySelector('#strip button').focus()`);
      await press('\uE007');
      await until(async () => (await focused()) === 'strip P', 'el foco en lo que se anuncia');
      assert.match(await heard('strip'), /Pixel apagado/);
      // Si la persona ya se ha ido a otro sitio mientras tardaba, no se le quita.
      await open('?on');
      await says('strip', 'Autónomo hasta las');
      await run(`window.__autonomy.next('hold'); document.querySelector('#strip button').focus()`);
      await press('\uE007');
      await says('strip', 'Apagando…');
      await run(`document.querySelector('#card button').focus(); window.__autonomy.release()`);
      await until(async () => (await text('strip')) === '', 'que se vaya la franja');
      await new Promise((resolve) => setTimeout(resolve, 100));
      assert.equal(await focused(), 'card Encender 8 horas');
    });

    await t.test('no se ofrece donde no se puede', async () => {
      await open('?other');
      await says('card', 'solo funciona con bots programadores que usan Claude Code');
      assert.equal(await run(`return document.querySelectorAll('#card button').length`), 0);
      await open('?asks');
      await says('card', 'Ponlo arriba en «Automático»');
      // Ni un instante mientras contesta: la página apunta si la ficha llega a pintarse.
      await open('?old');
      assert.equal(await run('return window.__autonomy.painted()'), false);
      assert.equal((await text('card')) + (await text('strip')), '');
    });
  } finally {
    if (session) await fetch(`${base}/session/${session}`, { method: 'DELETE' }).catch(() => {});
    driver?.kill();
    await vite.close();
  }
});

async function until(check: () => unknown, what: string): Promise<void> {
  const limit = Date.now() + 10_000;
  while (!(await check())) {
    if (Date.now() > limit) throw new Error(`No llega: ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 40));
  }
}

async function freePort(): Promise<number> {
  const server = createNetServer();
  await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const { port } = server.address() as { port: number };
  await new Promise<void>((resolve) => server.close(() => resolve()));
  return port;
}
