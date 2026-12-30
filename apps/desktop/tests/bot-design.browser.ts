// Diseñar un agente conversando con otro (#1771) en la app entera, con un daemon de mentira y solo con teclado, a 480 y
// 1280 px: añadirlo al equipo, hablar, abrir su propuesta, crearla una vez, y lo que pasa con cortes y propuestas nuevas.
// Con OMABOT_DESIGN_CAPTURES=<carpeta> guarda capturas.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import type { AddressInfo } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ENTER = '';
const NAME = 'Profesora Prueba';

test('Un agente diseñado conversando', { timeout: 170_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_DESIGN_CAPTURES;
  const vite = await createServer({ server: { host: '127.0.0.1', port: 0, strictPort: false }, optimizeDeps: { noDiscovery: true, include: [] } });
  let driver: ReturnType<typeof spawn> | undefined;
  let closeSession: (() => Promise<unknown>) | undefined;
  try {
    try { await vite.listen(); } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EPERM') throw error;
      t.skip('El entorno bloquea el puerto local que necesita la prueba');
      return;
    }
    const appPort = (vite.httpServer?.address() as AddressInfo).port;
    const driverPort = 9515 + Math.floor(Math.random() * 1000);
    driver = spawn('chromedriver', [`--port=${driverPort}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
    const wd = async (method: string, route: string, body?: unknown): Promise<any> => {
      const response = await fetch(`http://127.0.0.1:${driverPort}${route}`, { method, ...(body === undefined ? {} : { body: JSON.stringify(body) }) });
      const result = await response.json() as { value?: any };
      if (!response.ok || result.value?.error) throw new Error(result.value?.message ?? `WebDriver devolvió ${response.status}`);
      return result.value;
    };
    const until = async (check: () => Promise<unknown>, what: string) => {
      const deadline = Date.now() + 12_000;
      while (Date.now() < deadline) {
        if (await check().catch(() => false)) return;
        await new Promise((resolve) => setTimeout(resolve, 40));
      }
      const seen = await run<string>(`return document.querySelector('.invite, .notice, .problem')?.innerText ?? document.body.innerText.slice(0, 600)`).catch(() => '');
      throw new Error(`Tiempo agotado: ${what}. Se ve: ${seen}`);
    };
    await until(async () => (await wd('GET', '/status')).ready, 'chromedriver');
    const { sessionId } = await wd('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
      args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars'],
    } } } });
    closeSession = () => wd('DELETE', `/session/${sessionId}`);
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${sessionId}${route}`, body);
    const run = <T = any>(script: string, ...args: unknown[]): Promise<T> => command('POST', '/execute/sync', { script, args });
    const press = (value: string, times = 1) => command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard',
      actions: Array.from({ length: times }, () => [{ type: 'keyDown', value }, { type: 'keyUp', value }]).flat() }] });
    const text = () => run<string>(`return document.body.innerText.replace(/\\s+/g, ' ')`);
    const has = (words: string) => until(async () => (await text()).includes(words), words);
    const focused = () => run<string>(`return document.activeElement.id || document.activeElement.textContent.trim()`);
    /** Llega a un botón por su nombre y lo pulsa con el teclado. */
    const enter = async (label: string, times = 1) => {
      await until(() => run(`const b = [...document.querySelectorAll('button')].find((b) => !b.disabled && b.textContent.trim() === arguments[0]); b?.focus(); return document.activeElement === b`, label), label);
      await press(ENTER, times);
    };
    const type = (selector: string, value: string) => run(`const e = document.querySelector(arguments[0]); e.value = arguments[1]; e.dispatchEvent(new Event('input', { bubbles: true }))`, selector, value);
    const calls = (kind: string) => run<any[]>(`return window.__frame.design.calls.filter((call) => call.type === arguments[0])`, kind);
    const answer = (...args: unknown[]) => run(`return window.__frame.design.answer(...arguments)`, ...args);
    const fits = async (what: string) => assert.equal(await run(`return document.documentElement.scrollWidth <= innerWidth && [...document.querySelectorAll('.page, .invite, .design')].every((e) => e.scrollWidth <= e.clientWidth)`), true, `${what}: sin desbordamiento`);
    const shoot = async (name: string, selector?: string) => {
      if (!captures) return;
      if (selector) await run(`document.querySelector(arguments[0]).scrollIntoView({ block: 'center' })`, selector);
      await new Promise((resolve) => setTimeout(resolve, 900));
      await mkdir(captures, { recursive: true });
      await writeFile(path.join(captures, `${name}.png`), Buffer.from(await command('GET', '/screenshot'), 'base64'));
    };
    const open = async (width: number, query: string) => {
      await command('POST', '/goog/cdp/execute', { cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height: 900, deviceScaleFactor: 1, mobile: false } });
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/app-frame.html?disenador=${query}` });
      await until(() => run(`return !!window.__frame?.store.connected`), 'app');
      await run(`localStorage.clear(); window.__frame.store.view = { kind: 'agent', botId: null }`);
      await until(() => run(`return document.querySelector('#bot-phrase')`), 'nuevo agente');
    };

    for (const width of [1280, 480]) {
      await t.test(`de la primera frase al agente creado, con teclado (${width} px)`, async () => {
        await open(width, 'nadie');
        await has(`Diséñalo con ${NAME}`);
        await fits('nuevo agente');
        await shoot(`1-nuevo-agente-${width}`);
        await type('#bot-phrase', 'que haga los menús de casa');
        await enter(`Diséñalo con ${NAME}`);
        await has(`¿Añado a ${NAME} a tu equipo?`);
        await has('No podrá crearlo ni darle permisos');
        await until(async () => (await focused()) === 'Añadir y abrir su chat', 'foco en confirmar');
        assert.equal((await calls('create_bot')).length, 0, 'nada antes de confirmar');
        await fits('confirmación');
        await shoot(`2-confirmar-${width}`, '.invite');
        // Doble Intro: un solo alta.
        await press(ENTER, 2);
        await until(() => run(`return document.activeElement?.id === 'msg'`), 'foco en el cuadro de escribir');
        const created = await calls('create_bot');
        assert.equal(created.length, 1);
        assert.deepEqual([created[0].name, created[0].template, created[0].capabilities, created[0].skip_welcome], [NAME, 'dr-cascaron', ['bot_design'], true]);
        assert.equal(await run(`return document.querySelector('#msg').value`), 'Quiero un agente nuevo: que haga los menús de casa');

        await answer('¿Para cuántas personas cocináis?');
        await has('¿Para cuántas personas');
        assert.equal(await run(`return document.querySelectorAll('.design').length`), 0);
        await answer('Ya tienes la ficha de **Recetario**. Ábrela, cambia lo que quieras y créalo.', 'd1', { outside: ['web'], discarded: 1 });
        await has('Aún no existe. Te sugiere 2 permisos, sin conceder.');
        await has('Antes de proponerlo había leído páginas de internet.');
        await fits('tarjeta');
        await shoot(`3-propuesta-en-el-chat-${width}`);

        await enter('Revisar y crear');
        await until(() => run(`return document.querySelector('#bot-draft-name')?.value === 'Recetario'`), 'ficha');
        await has(`${NAME} te propone este agente`);
        await has('había leído páginas de internet');
        await has(`He quitado una cosa que ${NAME} proponía`);
        assert.deepEqual(await run(`return [...document.querySelectorAll('.need')].map((n) => [n.querySelector('strong').firstChild.textContent, n.querySelector('input').checked, n.querySelector('.why').textContent])`), [
          ['Recordar cosas', false, 'Para recordar lo que no os gusta.'], ['Buscar en internet', false, 'Para buscar recetas de temporada.'],
        ], 'sin marcar, y sin lo que la app no conoce');
        assert.equal(await run(`return document.querySelectorAll('.tests li').length`), 3);
        assert.equal(await run(`return document.querySelector('#bot-change')`), null, 'se cambia hablando, no con la IA auxiliar');
        await fits('ficha');
        await shoot(`4-ficha-${width}`);
        await shoot(`5-ficha-permisos-${width}`, '.needs');
        await shoot(`6-ficha-pruebas-${width}`, '.tests');

        // Cerrarla no la pierde, ni lo retocado.
        await type('#bot-draft-name', 'Fogones');
        await run(`document.querySelector('.need input').focus()`);
        await press(' ');
        await enter('Volver al chat');
        await enter('Revisar y crear');
        await until(() => run(`return document.querySelector('#bot-draft-name')?.value === 'Fogones'`), 'lo retocado');
        assert.deepEqual(await run(`return [...document.querySelectorAll('.need input')].map((b) => b.checked)`), [true, false]);

        // El corte llega con el agente ya creado: repetirlo no crea otro.
        await run('window.__frame.design.cut()');
        await enter('Crear agente');
        await has('se perdió la conexión');
        await enter('Crear agente', 2);
        await until(async () => (await calls('create_designed_bot')).length >= 2, 'repetido');
        await until(() => run(`return window.__frame.store.view.kind === 'chat'`), 'chat del nuevo');
        const [first] = await calls('create_designed_bot');
        assert.deepEqual([first.design_id, first.spec.name, first.spec.capabilities, first.spec.engine], ['d1', 'Fogones', ['memory'], 'default']);
        assert.equal(await run(`return window.__frame.store.bots.filter((b) => b.name === 'Fogones').length`), 1);

        // En el chat queda dicho que ya se creó, y no se puede crear de nuevo.
        await run(`return window.__frame.store.openBot(window.__frame.store.bots.find((b) => b.template === 'dr-cascaron'))`);
        await has('Ya lo has creado con esta propuesta.');
        assert.equal((await text()).includes('Revisar y crear'), false);
        await shoot(`7-creado-${width}`);
      });
    }

    await t.test('si ya está en el equipo sin poder proponer, se le permite al confirmarlo y se respeta lo escrito', async () => {
      await open(1280, 'antiguo');
      await run(`const s = window.__frame.store; s.setDraft(s.bots.find((b) => b.name === 'Huevo').channel_id, 'A medias')`);
      await enter('Diséñalo con Huevo');
      await has('¿Dejas que Huevo te proponga agentes?');
      await enter('Ahora no');
      await until(async () => (await focused()) === 'Diséñalo con Huevo', 'vuelve el foco');
      assert.equal((await run('return window.__frame.design.calls')).length, 0);
      await press(ENTER);
      await enter('Permitir y abrir su chat');
      await until(() => run(`return document.activeElement?.id === 'msg'`), 'chat');
      assert.equal(await run(`return document.querySelector('#msg').value`), 'A medias');
      assert.deepEqual((await calls('update_bot_checked')).map((call) => call.capabilities), [['memory', 'bot_design']]);
      assert.equal((await calls('create_bot')).length, 0);
      // La siguiente vez, directo al chat.
      await run(`window.__frame.store.view = { kind: 'agent', botId: null }`);
      await enter('Diséñalo con Huevo');
      await until(() => run(`return document.activeElement?.id === 'msg'`), 'chat otra vez');
      assert.equal((await calls('update_bot_checked')).length, 1);
    });

    await t.test('un corte al añadirlo no deja dos', async () => {
      await open(1280, 'nadie');
      await run('window.__frame.design.cut()');
      await enter(`Diséñalo con ${NAME}`);
      await enter('Añadir y abrir su chat');
      await has('No ha salido');
      await run(`window.__frame.store.channels = [...window.__frame.store.channels]`);
      await enter('Añadir y abrir su chat');
      await until(() => run(`return window.__frame.store.view.kind === 'chat'`), 'chat');
      assert.equal((await calls('create_bot')).length, 1);
    });

    for (const event of [true, false]) {
      await t.test(`con la respuesta perdida se recupera el agente ya creado, ${event ? 'visible' : 'invisible'} en el equipo`, async () => {
        await open(1280, 'antiguo');
        await run(`return window.__frame.store.openBot(window.__frame.store.bots.find((b) => b.name === 'Huevo'))`);
        await answer('Lista.', 'd1');
        await enter('Revisar y crear');
        await run(event ? 'window.__frame.design.lose()' : 'window.__frame.design.cut()');
        await enter('Crear agente');
        await has('se perdió la conexión');
        const label = event ? 'Abrir su chat' : 'Crear agente';
        if (event) {
          // El nombre ya está en el equipo: es el suyo, no un duplicado.
          await has('Ya lo has creado con esta propuesta.');
          await shoot('8-respuesta-perdida-1280');
          await enter('Volver al chat');
          await has('Ya lo has creado con esta propuesta.');
          assert.equal((await text()).includes('Revisar y crear'), false, 'la tarjeta también lo sabe');
          await run(`window.__frame.store.view = { kind: 'agent', botId: null, design: 'd1' }`);
        }
        await enter(label);
        await until(() => run(`return window.__frame.store.view.kind === 'chat' && window.__frame.store.activeBot?.name === 'Recetario'`), 'chat del creado');
        assert.equal((await text()).includes('Ya hay'), false, 'sin error de nombre');
        assert.equal(await run(`return window.__frame.store.bots.filter((b) => b.name === 'Recetario').length`), 1);
      });
    }

    await t.test('un nombre repetido de verdad se sigue corrigiendo', async () => {
      await open(1280, 'antiguo');
      await run(`return window.__frame.store.openBot(window.__frame.store.bots.find((b) => b.name === 'Huevo'))`);
      await answer('Lista.', 'd1');
      await enter('Revisar y crear');
      await until(() => run(`return document.querySelector('#bot-draft-name')`), 'ficha');
      await type('#bot-draft-name', 'Coordi');
      await enter('Crear agente');
      await until(async () => (await focused()) === 'bot-draft-name', 'foco en el nombre');
      assert.equal((await calls('create_designed_bot')).length, 0);
    });

    await t.test('a quien ya gestiona el equipo no se le presenta como si no pudiera crear', async () => {
      await open(1280, 'jefe');
      await enter('Diséñalo con Huevo');
      await has('Ya podía crear agentes por su cuenta y eso no cambia');
      assert.equal((await text()).includes('No podrá crearlo'), false);
      await fits('confirmación');
      await shoot('9-ya-gestiona-el-equipo-1280', '.invite');
      await enter('Permitir y abrir su chat');
      await until(() => run(`return document.activeElement?.id === 'msg'`), 'chat');
      assert.deepEqual((await calls('update_bot_checked')).map((call) => call.capabilities), [['coordination', 'bot_design']]);
      // Si cambia entre leerlo y confirmarlo, se vuelve a preguntar.
      await open(1280, 'antiguo');
      await enter('Diséñalo con Huevo');
      await run(`window.__frame.design.grant(['coordination'])`);
      await enter('Permitir y abrir su chat');
      await has('ha cambiado lo que puede hacer');
      await has('Ya podía crear agentes');
      assert.equal((await calls('update_bot_checked')).length, 0);
    });

    await t.test('una propuesta nueva sustituye a la que estaba abierta', async () => {
      await open(1280, 'antiguo');
      await run(`return window.__frame.store.openBot(window.__frame.store.bots.find((b) => b.name === 'Huevo'))`);
      await answer('Primera.', 'd1');
      await enter('Revisar y crear');
      await until(() => run(`return document.querySelector('#bot-draft-name')`), 'ficha');
      await answer('Segunda.', 'd2');
      await enter('Crear agente');
      await has('Esta propuesta ya no vale');
      assert.equal(await run(`return window.__frame.store.bots.some((b) => b.name === 'Recetario')`), false);
      await enter('Volver al chat');
      await until(() => run(`return document.querySelectorAll('.design').length === 1`), 'solo la nueva');
      await enter('Revisar y crear');
      await enter('Crear agente');
      await until(() => run(`return window.__frame.store.bots.filter((b) => b.name === 'Recetario').length === 1`), 'creado');
      assert.deepEqual((await calls('create_designed_bot')).map((call) => call.design_id), ['d1', 'd2']);
    });

    await t.test('con un omabotd anterior la opción no aparece', async () => {
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/app-frame.html?disenador=nadie&anterior` });
      await until(() => run(`return !!window.__frame?.store.connected`), 'app');
      await run(`window.__frame.store.view = { kind: 'agent', botId: null }`);
      await has('Nuevo agente desde plantilla');
      assert.equal((await text()).includes('Diséñalo con'), false);
    });
  } finally {
    await closeSession?.().catch(() => {});
    driver?.kill();
    await vite.close();
  }
});
