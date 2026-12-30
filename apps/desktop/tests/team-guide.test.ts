import assert from 'node:assert/strict';
import { createServer as createNetServer } from 'node:net';
import { spawn, spawnSync } from 'node:child_process';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer } from './vite-server.ts';
import { applyBotEvent, canApplyBotSnapshot, canLeaveTeamSetup, effectiveBotEngine, findCreatedBot, firstTeamTemplates, mergeCreatedBot, optionalTeamTemplates, overlayConfirmedBots, proposedTeammate, reconcileConfirmedBots, retryCreation, teamMatches, withSelectedEngine } from '../src/lib/team-guide.ts';
import { createGalleryConnection } from '../e2e/team-gallery-connection.ts';
import type { Bot, BotTemplate } from '../src/lib/types.ts';

const template = { id: 'developer', name: 'Programador', capabilities: ['dev'], group: 'dev',
  blurb: '', soul: '', instructions: '', mascot: { kind: 'hexagono', material: 'mixto', color: '#bb9af7' } } satisfies BotTemplate;
const homonym = { id: 'personal', name: 'Programador', template: 'assistant', engine: 'codex',
  created_at_ms: 0, mascot_seed: 1 } satisfies Bot;
const differentConfig = { ...homonym, id: 'personalizado', name: 'Otro nombre', template: 'developer',
  capabilities: [] } satisfies Bot;

test('la vista previa conserva por separado el homónimo y el bot de la plantilla con otros permisos', () => {
  assert.deepEqual(teamMatches(template, [homonym, differentConfig]), [
    { bot: homonym, sameTemplate: false, sameName: true },
    { bot: differentConfig, sameTemplate: true, sameName: false },
  ]);
  assert.deepEqual(teamMatches(template, [{ ...homonym, name: 'No coincide' }]), []);
});

test('la propuesta del primer equipo usa la plantilla y permite ajustar el motor después', () => {
  assert.deepEqual(proposedTeammate(template, 'codex'), {
    name: 'Programador', template: 'developer', is_front: false, engine: 'codex',
    soul: '', instructions: '', mascot: template.mascot, capabilities: ['dev'],
  });
});

test('una propuesta personalizada parte del motor seleccionado y el desplegable sigue siendo editable', () => {
  const teamSetup = readFileSync(new URL('../src/lib/TeamSetup.svelte', import.meta.url), 'utf8');
  const editor = readFileSync(new URL('../src/lib/AgentEditor.svelte', import.meta.url), 'utf8');
  assert.match(teamSetup, /<AgentEditor[^>]*initialEngine=\{engine\}/);
  assert.match(editor, /let engine = \$state\(untrack\(\(\) => original\?\.engine \?\? initialEngine \?\? 'default'\)\)/);
  assert.match(editor, /<select class="select" bind:value=\{engine\} disabled=\{saving\}>/);
  assert.match(editor, /return withSelectedEngine\(\{/);
});

test('la ficha permite cambiar de motor y envía el valor seleccionado al crear el agente', async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }

  // Caché propia: con la de node_modules/.vite, otras pruebas de navegador la regeneran con otra
  // configuración y esta servía sus dependencias como «504 Outdated Optimize Dep».
  const cacheDir = await mkdtemp(join(tmpdir(), 'omabot-team-guide-vite-'));
  // Se borra aunque falle la creación de Vite o su cierre.
  t.after(() => rm(cacheDir, { recursive: true, force: true }));
  const vite = await createServer({
    cacheDir,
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
        args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage'],
      } } },
    });
    session = created.sessionId;
    const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
    await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/tests/fixtures/agent-editor.html` });
    try {
      await waitUntil(async () => command('POST', '/execute/sync', {
        script: 'return !!document.querySelector("form select.select")', args: [],
      }));
    } catch (error) {
      const state = await command('POST', '/execute/sync', {
        script: 'return {url:location.href,title:document.title,text:document.body.innerText,html:document.body.innerHTML.slice(0,1000)}', args: [],
      }).catch((failure) => String(failure));
      const logs = await command('POST', '/log', { type: 'browser' }).catch((failure) => String(failure));
      throw new Error(`${error}; estado=${JSON.stringify(state)}; consola=${JSON.stringify(logs)}`);
    }

    const select = await command('POST', '/element', { using: 'css selector', value: 'form select.select' });
    const selectId = select['element-6066-11e4-a52e-4f735466cecf'];
    const value = (await command('POST', '/execute/sync', {
      script: 'return arguments[0].value',
      args: [{ 'element-6066-11e4-a52e-4f735466cecf': selectId }],
    }));
    assert.equal(value, 'codex', 'la ficha debe abrir con Codex, aunque Ollama sea el predeterminado del daemon');
    await command('POST', '/execute/sync', {
      script: 'arguments[0].value = "claude"; arguments[0].dispatchEvent(new Event("change", { bubbles: true }))',
      args: [{ 'element-6066-11e4-a52e-4f735466cecf': selectId }],
    });
    await waitUntil(async () => command('POST', '/execute/sync', {
      script: 'return document.querySelector("form select.select").value === "claude"', args: [],
    }));
    await waitUntil(async () => command('POST', '/execute/sync', {
      script: 'return !document.querySelector("button[type=submit]").disabled', args: [],
    }));
    const submit = await command('POST', '/element', { using: 'css selector', value: 'button[type="submit"]' });
    await command('POST', `/element/${submit['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
    const spec = await waitUntil(async () => command('POST', '/execute/sync', {
      script: 'return window.__submittedSpec ?? null', args: [],
    }), driver);
    assert.equal(spec.engine, 'claude');

    const galleryUrl = `http://127.0.0.1:${appPort}/e2e/team-gallery.html`;
    await command('POST', '/url', { url: `${galleryUrl}?screen=team&state=respuesta-perdida` });
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return document.documentElement.dataset.galleryReady === "true"', args: [],
    }), driver);
    const lostAck = await command('POST', '/execute/sync', {
      script: 'return {ids:window.__gallery.created, text:document.body.innerText, add:!![...document.querySelectorAll("button")].find(b=>b.textContent.includes("Añadir Asistente"))}', args: [],
    });
    assert.deepEqual(lostAck.ids, ['bot-assistant']);
    assert.match(lostAck.text, /La respuesta se perdió/);
    assert.match(lostAck.text, /Siguiente paso:/);
    assert.equal(lostAck.add, false);
    await command('POST', '/execute/sync', { script: 'window.__gallery.applyDelayedStaleList()', args: [] });
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return ![...document.querySelectorAll("button")].find(b=>b.textContent.includes("Añadir Asistente")) && document.body.innerText.includes("Siguiente paso:")', args: [],
    }), driver);
    await command('POST', '/execute/sync', {
      script: 'window.__gallery.updateFromServer("bot-assistant", {engine:"codex",capabilities:["dev"]})', args: [],
    });
    const checkAfterUpdate = await command('POST', '/element', {
      using: 'xpath', value: "//button[normalize-space()='Volver a comprobar']",
    });
    await command('POST', `/element/${checkAfterUpdate['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return document.body.innerText.includes("IA actual: Codex") && document.body.innerText.includes("Capacidades: puede trabajar en el código")', args: [],
    }), driver);
    await command('POST', '/execute/sync', { script: 'window.__gallery.removeFromServer("bot-assistant")', args: [] });
    const checkAfterRemoval = await command('POST', '/element', {
      using: 'xpath', value: "//button[normalize-space()='Volver a comprobar']",
    });
    await command('POST', `/element/${checkAfterRemoval['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return !![...document.querySelectorAll("button")].find(b=>b.textContent.includes("Añadir Asistente")) && !document.body.innerText.includes("Siguiente paso:") && !document.body.innerText.includes("La respuesta se perdió")', args: [],
    }), driver);

    await command('POST', '/url', { url: `${galleryUrl}?screen=team&state=corte&duringCut=update&bot=ask` });
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return document.documentElement.dataset.galleryReady === "true" && document.querySelector("[data-bot=bot-assistant]")?.innerText.includes("Tiene permisos propios") && document.body.innerText.includes("IA actual: Codex")', args: [],
    }), driver);
    const cut = await command('POST', '/execute/sync', {
      script: 'return {ids:window.__gallery.created, events:window.__gallery.connectionEvents, connected:window.__gallery.isConnected(), text:document.body.innerText, add:!![...document.querySelectorAll("button")].find(b=>b.textContent.includes("Añadir Asistente"))}', args: [],
    });
    assert.deepEqual(cut.ids, ['bot-assistant']);
    assert.deepEqual(cut.events, ['disconnected', 'connected']);
    assert.equal(cut.connected, true);
    assert.match(cut.text, /Capacidades: puede trabajar en el código/);
    assert.match(cut.text, /La respuesta se perdió/);
    assert.match(cut.text, /Siguiente paso:/);
    assert.equal(cut.add, false);
    await command('POST', '/execute/sync', {
      script: 'window.__gallery.deleteFromServerAndEmit("bot-assistant")', args: [],
    });
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return !![...document.querySelectorAll("button")].find(b=>b.textContent.includes("Añadir Asistente")) && !document.body.innerText.includes("Siguiente paso:") && !document.body.innerText.includes("La respuesta se perdió")', args: [],
    }), driver);

    await command('POST', '/url', { url: `${galleryUrl}?screen=team&state=equipo` });
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return !!window.__gallery?.openTeam', args: [],
    }), driver);
    await command('POST', '/execute/sync', { script: 'window.__gallery.openTeam()', args: [] });
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return document.documentElement.dataset.galleryReady === "true"', args: [],
    }), driver);
    await new Promise((resolve) => setTimeout(resolve, 500));
    await command('POST', '/execute/sync', { script: 'window.__gallery.removeFromServer("bot-programador")', args: [] });
    const refresh = await command('POST', '/element', { using: 'xpath', value: "//button[normalize-space()='Volver a comprobar']" });
    await command('POST', `/element/${refresh['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
    try {
      await waitUntil(() => command('POST', '/execute/sync', {
        script: 'return !![...document.querySelectorAll("button")].find(b=>b.textContent.includes("Añadir Programador"))', args: [],
      }), driver);
    } catch (error) {
      const state = await command('POST', '/execute/sync', {
        script: 'return {connected:window.__gallery.isConnected(),server:window.__gallery.botIds(),text:document.body.innerText,buttons:[...document.querySelectorAll("footer button")].map(b=>({text:b.textContent,disabled:b.disabled}),),fieldset:document.querySelector("fieldset")?.disabled}', args: [],
      }).catch((failure) => String(failure));
      throw new Error(`${error}; estado=${JSON.stringify(state)}`);
    }

    // Observación 672 de #780: la recarga global del store que empezó al reconectar termina
    // después de una baja, un cambio de IA y un alta ajena, con la lista que leyó al empezar.
    await command('POST', '/url', { url: `${galleryUrl}?screen=team&state=equipo` });
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return document.documentElement.dataset.galleryReady === "true"', args: [],
    }), driver);
    await new Promise((resolve) => setTimeout(resolve, 500));
    await command('POST', '/execute/async', {
      script: 'const done = arguments[arguments.length - 1]; window.__gallery.holdNextListBots(); window.__gallery.disconnect().then(() => window.__gallery.reconnect()).then(() => done(true));', args: [],
    });
    const settledScript = 'const check=[...document.querySelectorAll("footer button")].find(b=>b.textContent.trim()==="Volver a comprobar"); return window.__gallery.hasHeldListBots() && !!check && !check.disabled && !document.querySelector("fieldset").disabled';
    await waitUntil(() => command('POST', '/execute/sync', { script: settledScript, args: [] }), driver);
    await command('POST', '/execute/async', {
      script: 'const done = arguments[arguments.length - 1]; Promise.all([window.__gallery.deleteFromServerAndEmit("bot-redactor"), window.__gallery.updateFromServerAndEmit("bot-investigador", {engine:"codex"}), window.__gallery.createFromServerAndEmit({id:"bot-asistente-externo", name:"Asistente", template:"assistant", engine:"codex"})]).then(() => done(true));', args: [],
    });
    const cardText = (name: string) => `([...document.querySelectorAll(".card")].find(c=>c.querySelector("h3")?.textContent==="${name}")?.innerText ?? "")`;
    const freshScript = `const add=(n)=>!![...document.querySelectorAll("button")].find(b=>b.textContent.includes("Añadir "+n)); return add("Redactor") && !add("Asistente") && ${cardText('Investigador')}.includes("IA actual: Codex") && ${cardText('Asistente')}.includes("IA actual: Codex")`;
    await waitUntil(() => command('POST', '/execute/sync', { script: freshScript, args: [] }), driver);
    // Espera también si el store descarta la lista antigua (#808).
    assert.equal(await command('POST', '/execute/async', {
      script: 'const done=arguments[0]; window.__gallery.releaseHeldListBots().then(()=>done(true), e=>done(String(e)))', args: [],
    }), true);
    const afterStale = await command('POST', '/execute/sync', {
      script: `return {fresh: (() => { ${freshScript} })(), redactor: ${cardText('Redactor')}, investigador: ${cardText('Investigador')}, asistente: ${cardText('Asistente')}}`, args: [],
    });
    assert.equal(afterStale.fresh, true, `la recarga antigua repuso fichas: ${JSON.stringify(afterStale)}`);
    assert.doesNotMatch(afterStale.redactor, /Ya existe/);

    // Reintentar el alta tras la baja crea una sola ficha nueva, también al volver a comprobar.
    const addWriter = await command('POST', '/element', {
      using: 'xpath', value: "//button[normalize-space()='Añadir Redactor al equipo']",
    });
    await command('POST', `/element/${addWriter['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
    await waitUntil(() => command('POST', '/execute/sync', {
      script: 'return document.body.innerText.includes("Redactor ya forma parte del equipo")', args: [],
    }), driver);
    const recheck = await command('POST', '/element', { using: 'xpath', value: "//button[normalize-space()='Volver a comprobar']" });
    await command('POST', `/element/${recheck['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
    await waitUntil(() => command('POST', '/execute/sync', { script: settledScript.replace('window.__gallery.hasHeldListBots() && ', ''), args: [] }), driver);
    const retried = await command('POST', '/execute/sync', {
      script: `return {created: window.__gallery.created, redactor: ${cardText('Redactor')}, server: window.__gallery.botIds()}`, args: [],
    });
    assert.deepEqual(retried.created, ['bot-writer']);
    assert.equal(retried.server.filter((id: string) => id === 'bot-writer').length, 1);
    assert.equal((retried.redactor.match(/Ya está en tu equipo|Ya existe/g) ?? []).length, 1);

    const evaluate = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const openScenario = async (state: string) => {
      await command('POST', '/url', { url: `${galleryUrl}?screen=team&state=${state}` });
      await waitUntil(() => evaluate('return document.documentElement.dataset.galleryReady === "true"'), driver);
    };
    const createCustom = async (state: string) => {
      await openScenario(state);
      await evaluate(`window.__gallery.applyDelayedStaleList();
        document.querySelector('[aria-label="Cambiar la propuesta de Asistente"]').click()`);
      await waitUntil(() => evaluate(`return !!document.querySelector('form input[maxlength="40"]')`), driver);
      await evaluate(`const name=document.querySelector('form input[maxlength="40"]');
        name.value="Apoyo"; name.dispatchEvent(new Event("input",{bubbles:true}));
        document.querySelector('form button[type=submit]').click()`);
      await waitUntil(() => evaluate('return window.__gallery.created.length && !!document.querySelector("#team-guide-title")'), driver);
    };
    await createCustom('sin-evento');
    await waitUntil(() => evaluate('return document.querySelector("fieldset")?.disabled === false'), driver);
    const custom = await evaluate(`return ${cardText('Asistente')}`);
    assert.match(custom, /Apoyo/);
    assert.doesNotMatch(custom, /Añadir Asistente/);
    assert.equal(await evaluate('return window.__gallery.storeBot("bot-assistant")?.name'), 'Apoyo');

    for (const change of ['baja', 'cambio']) {
      await createCustom(`${change}-antes-del-acuse&failAfterCreate`);
      await waitUntil(() => evaluate('return document.body.innerText.includes("No se pudo comprobar el equipo")'), driver);
      const { card, bot } = await evaluate(`return {card:${cardText('Asistente')}, bot:window.__gallery.storeBot("bot-assistant")}`);
      if (change === 'baja') {
        assert.match(card, /Añadir Asistente/);
        assert.equal(bot, null);
      } else {
        assert.match(card, /IA actual: Codex/);
        assert.match(card, /puede trabajar en el código/);
        assert.equal(bot.engine, 'codex');
        assert.deepEqual(bot.capabilities, ['dev']);
      }
    }

    await openScenario('cambio-antes-del-acuse');
    await evaluate('document.querySelector(".card button.primary").click()');
    await waitUntil(() => evaluate('return window.__gallery.created.length && !document.querySelector("fieldset").disabled'), driver);
    const changed = await evaluate(`return ${cardText('Asistente')}`);
    assert.match(changed, /IA actual: Codex/);
    assert.match(changed, /puede trabajar en el código/);

    await openScenario('baja-antes-del-acuse');
    await evaluate('document.querySelector(".card button.primary").click()');
    await waitUntil(() => evaluate('return window.__gallery.created.length && !document.querySelector("fieldset").disabled'), driver);
    const deleted = await evaluate(`return {card:${cardText('Asistente')}, ids:window.__gallery.storeBotIds(), text:document.body.innerText}`);
    assert.match(deleted.card, /Añadir Asistente/);
    assert.ok(!deleted.ids.includes('bot-assistant'));
    assert.doesNotMatch(deleted.text, /ya forma parte del equipo|La respuesta se perdió|Siguiente paso:/);
  } finally {
    if (session && driver?.exitCode === null) {
      try {
        await fetch(`http://127.0.0.1:${(driver.spawnargs.find((arg) => arg.startsWith('--port=')) ?? '').slice(7)}/session/${session}`, { method: 'DELETE' });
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
    if (process?.exitCode !== null && process?.exitCode !== undefined) throw new Error(`El proceso de ChromeDriver terminó (${process.exitCode})`);
    try {
      const result = await probe();
      if (result !== false && result !== null) return result as T;
    } catch (error) { lastError = error; }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`No se cumplió la condición del navegador${lastError ? `: ${lastError}` : ''}`);
}

test('las fichas heredadas muestran el motor predeterminado del daemon', () => {
  assert.equal(effectiveBotEngine('default', 'ollama'), 'ollama');
  assert.equal(effectiveBotEngine('codex', 'ollama'), 'codex');
});

test('el primer recorrido recomienda asistentes generales y ofrece alternativas', () => {
  const templates = ['developer', 'dr-cascaron', 'researcher', 'assistant', 'writer', 'reviewer'].map((id) => ({
    ...template, id, name: id,
  }));
  assert.deepEqual(firstTeamTemplates(templates).map(({ id }) => id), ['assistant', 'writer', 'researcher']);
  assert.deepEqual(optionalTeamTemplates(templates).map(({ id }) => id), ['developer', 'dr-cascaron']);
});

test('el alta bloquea la navegación hasta que la petición termina', () => {
  assert.equal(canLeaveTeamSetup(true), false);
  assert.equal(canLeaveTeamSetup(false), true);
});

test('la guía deja claro que se puede ir al chat sin repositorio y dónde indicar ficheros locales', () => {
  const teamSetup = readFileSync(new URL('../src/lib/TeamSetup.svelte', import.meta.url), 'utf8');
  const editor = readFileSync(new URL('../src/lib/AgentEditor.svelte', import.meta.url), 'utf8');
  assert.match(teamSetup, /directamente al chat sin configurar un repositorio ni un servicio de proyectos/);
  assert.match(teamSetup, /carpeta existente en «Directorio de trabajo»/);
  assert.match(editor, /<span>Directorio de trabajo<\/span>/);
});

test('si el evento llega antes que el acuse, el primer bot se muestra una sola vez', () => {
  const snapshot = mergeCreatedBot([homonym], differentConfig, 'event');
  const reply = { ...differentConfig, name: 'Nombre del acuse' };
  const result = mergeCreatedBot(snapshot, reply, 'reply');
  assert.deepEqual(result.map(({ id }) => id), [homonym.id, reply.id]);
  assert.equal(result[1].name, 'Nombre del acuse');
});

test('si el acuse llega antes que el evento, se conserva el bot del acuse sin duplicarlo', () => {
  const reply = { ...differentConfig, name: 'Nombre del acuse' };
  const snapshot = mergeCreatedBot([homonym], reply, 'reply');
  const result = mergeCreatedBot(snapshot, differentConfig, 'event');
  assert.deepEqual(result.map(({ id }) => id), [homonym.id, reply.id]);
  assert.equal(result[1].name, 'Nombre del acuse');
});

test('la recuperación solo identifica un ID nuevo con la configuración completa solicitada', () => {
  const spec = proposedTeammate(template, 'codex');
  const beforeIds = new Set([homonym.id]);
  const sameNameOtherTemplate = { ...homonym, name: spec.name, engine: spec.engine,
    soul: spec.soul, instructions: spec.instructions, capabilities: [...spec.capabilities], mascot: template.mascot };
  const sameTemplateOtherName = { ...differentConfig, engine: spec.engine, soul: spec.soul,
    instructions: spec.instructions, capabilities: [...spec.capabilities], mascot: template.mascot };
  const exact = { ...sameTemplateOtherName, id: 'bot-creado', name: spec.name };

  assert.equal(findCreatedBot(beforeIds, [sameNameOtherTemplate, sameTemplateOtherName], spec), undefined);
  assert.equal(findCreatedBot(beforeIds, [exact], spec)?.id, 'bot-creado');
  assert.equal(findCreatedBot(new Set([exact.id]), [exact], spec), undefined);
  assert.equal(findCreatedBot(beforeIds, [{ ...exact, personal_config: true }], spec), undefined);
  assert.equal(findCreatedBot(beforeIds, [{ ...exact, workdir: '/ruta-ficticia' }], spec), undefined);
  assert.equal(findCreatedBot(beforeIds, [{ ...exact, is_front: true }], spec), undefined);
});

test('la recuperación reconoce el alta tal como la normaliza el daemon', () => {
  const spec = { ...proposedTeammate(template, 'codex'), workdir: '~/notas' };
  const saved = { id: 'bot-creado', name: spec.name, template: spec.template, engine: 'codex', mascot_seed: 1, created_at_ms: 0,
    capabilities: [...spec.capabilities], workdir: '/inicio-ficticio/notas',
    mascot: { kind: 'pixel', material: 'gummy', shape: 'hexagono', style: 'mixto', color: '#bb9af7', accessory: 'none' } } satisfies Bot;
  const found = (bot: Bot, workdir = spec.workdir) => findCreatedBot(new Set(), [bot], { ...spec, workdir })?.id;
  assert.equal(found(saved), 'bot-creado');
  assert.equal(found({ ...saved, workdir: '/inicio-ficticio' }, '~'), 'bot-creado');
  assert.equal(found({ ...saved, workdir: '/inicio-ficticio/otras-notas' }), undefined);
  assert.equal(found({ ...saved, workdir: undefined }), undefined);
  assert.equal(found(saved, '/notas'), undefined, 'una ruta absoluta se compara entera');
  assert.equal(found({ ...saved, mascot: { ...saved.mascot, accessory: 'bow' } }), undefined);
});

test('al reintentar un alta sin confirmar solo se crea si el daemon no la guardó', () => {
  const spec = proposedTeammate(template, 'codex');
  const saved = { ...homonym, id: 'bot-creado', template: template.id, capabilities: [...spec.capabilities], mascot: template.mascot } satisfies Bot;
  const pending = { beforeIds: new Set([homonym.id]), spec };
  assert.deepEqual(retryCreation(pending, [homonym], spec), { kind: 'create' });
  assert.deepEqual(retryCreation(pending, [homonym, saved], spec), { kind: 'recovered', bot: saved });
  assert.deepEqual(retryCreation(pending, [homonym, saved], { ...spec, name: 'Otro' }), { kind: 'changed', bot: saved });
  // Uno idéntico que ya estaba antes de pedir el alta no es el alta.
  assert.deepEqual(retryCreation({ beforeIds: new Set([saved.id]), spec }, [saved], spec), { kind: 'create' });
});

test('una lectura fresca reconcilia altas locales, actualiza sus datos y retira las bajas', () => {
  const confirmed = [{ bot: differentConfig, revision: 8 }];
  const stale = reconcileConfirmedBots([homonym], confirmed, 7);
  assert.deepEqual(stale.confirmed, confirmed);
  assert.deepEqual(stale.removedIds, []);

  const updated = { ...differentConfig, engine: 'claude', capabilities: ['dev'] };
  assert.deepEqual(reconcileConfirmedBots([updated], confirmed, 7).confirmed, confirmed);
  const current = reconcileConfirmedBots([homonym, updated], confirmed, 8);
  assert.deepEqual(current.confirmed, [{ bot: updated, revision: 8 }]);
  assert.deepEqual(current.removedIds, []);
  const visible = overlayConfirmedBots([homonym, updated], current.confirmed.map(({ bot }) => bot));
  assert.equal(visible[1].engine, 'claude');
  assert.deepEqual(visible[1].capabilities, ['dev']);

  const removed = reconcileConfirmedBots([homonym], current.confirmed, 8);
  assert.deepEqual(removed.confirmed, []);
  assert.deepEqual(removed.removedIds, [differentConfig.id]);
});

test('los eventos llevan bajas, cambios de IA y altas ajenas a la lista propia de la guía', () => {
  const external = { ...homonym, id: 'bot-externo', name: 'Asistente', template: 'assistant' };
  let bots: Bot[] = [homonym, differentConfig];
  bots = applyBotEvent(bots, { type: 'bot_deleted', bot_id: homonym.id });
  bots = applyBotEvent(bots, { type: 'bot_updated', bot: { ...differentConfig, engine: 'claude' } });
  bots = applyBotEvent(bots, { type: 'bot_created', bot: external });
  // Repetidos o tardíos no duplican ni resucitan fichas.
  bots = applyBotEvent(bots, { type: 'bot_created', bot: external });
  bots = applyBotEvent(bots, { type: 'bot_updated', bot: homonym });
  bots = applyBotEvent(bots, { type: 'bot_deleted', bot_id: homonym.id });
  assert.deepEqual(bots.map(({ id }) => id), [differentConfig.id, external.id]);
  assert.equal(bots[0].engine, 'claude');
});

test('una lectura obsoleta no se aplica tras un evento, cambio de conexión o desmontaje', () => {
  const before = [homonym];
  const updated = [...before, differentConfig];
  assert.equal(canApplyBotSnapshot(before, before, 2, 2, true), true);
  assert.equal(canApplyBotSnapshot(before, updated, 2, 2, true), false);
  assert.equal(canApplyBotSnapshot(before, before, 2, 3, true), false);
  assert.equal(canApplyBotSnapshot(before, before, 2, 2, false), false);
  const confirmedBot = { ...differentConfig, name: 'Nombre del evento' };
  const overlaid = overlayConfirmedBots([homonym], [confirmedBot]);
  assert.deepEqual(overlaid.map(({ id }) => id), [homonym.id, confirmedBot.id]);
  const updatedHomonym = { ...homonym, name: 'Nombre actualizado' };
  assert.equal(overlayConfirmedBots([homonym], [updatedHomonym])[0], updatedHomonym);
});

test('el corte ficticio se emite una vez y la reconexión permite reintentar sin duplicar', async () => {
  const events: string[] = [];
  const connection = createGalleryConnection(true, true, async (event) => { events.push(event.state); });
  const saved = { ...differentConfig, id: 'bot-guardado', name: template.name };
  const bots: Bot[] = [];
  let createCalls = 0;
  const attempt = async () => {
    if (teamMatches(template, bots).length) return 'already-present';
    createCalls += 1;
    bots.push(saved);
    await connection.cutAfterCreate();
    return 'saved';
  };

  assert.equal(await attempt(), 'saved');
  assert.equal(connection.connected, false);
  assert.equal(await connection.cutAfterCreate(), false);
  await connection.reconnect();
  assert.equal(await attempt(), 'already-present');
  await connection.reconnect();
  assert.equal(createCalls, 1);
  assert.deepEqual(bots.map(({ id }) => id), ['bot-guardado']);
  assert.deepEqual(events, ['disconnected', 'connected']);
});
