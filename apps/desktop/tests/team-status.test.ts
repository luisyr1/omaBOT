import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';
import { openGalleryBots } from '../e2e/team-gallery-bots.ts';
import { matchesSetting, sectionForSetting, SETTINGS_PAGES } from '../src/lib/settings.ts';
import { botAvailability, botPermissions, inheritedPermissions, teamListState } from '../src/lib/team-status.ts';
import type { BotState } from '../src/lib/types.ts';

test('cada estado del bot dice si está disponible, trabajando o esperando y qué hacer después', () => {
  const label = (state: BotState) => botAvailability(true, state).label;
  for (const state of ['idle', 'sleeping', 'celebrating'] as const) assert.equal(label(state), 'Disponible');
  for (const state of ['listening', 'thinking', 'working', 'patrolling'] as const) assert.equal(label(state), 'Trabajando');
  assert.equal(label('waiting_approval'), 'Espera tu decisión');
  assert.equal(label('blocked'), 'En pausa');
  assert.equal(label('error'), 'Con un error');
  assert.match(botAvailability(true, 'waiting_approval').next, /«Te necesita»/);
  assert.match(botAvailability(true, 'idle').next, /chat/);
  for (const state of ['idle', 'working', 'waiting_approval', 'error'] as const) {
    assert.ok(botAvailability(true, state).next.endsWith('.'), state);
  }
});

test('sin conexión no se afirma que un bot esté disponible', () => {
  for (const state of ['idle', 'working', 'waiting_approval'] as const) {
    assert.deepEqual(botAvailability(false, state), {
      label: 'Estado sin confirmar', next: 'Espera a que vuelva la conexión con omabotd.', tone: 'unknown',
    });
  }
});

test('la línea de permisos dice que se heredan los del equipo sin prometer autonomía total', () => {
  assert.equal(inheritedPermissions('auto'),
    'Usa los permisos del equipo: hace solo lo que se puede comprobar como seguro y te pregunta lo demás.');
  assert.equal(inheritedPermissions('ask'),
    'Usa los permisos del equipo: te pregunta antes de actuar, salvo lo que ya permitan tus reglas.');
  for (const mode of ['auto', 'ask'] as const) assert.doesNotMatch(inheritedPermissions(mode), /todo|siempre|sin preguntar/i);
});

test('los permisos de un bot existente distinguen herencia, excepción y lectura fallida', () => {
  assert.equal(botPermissions(undefined), 'Comprobando sus permisos…');
  assert.match(botPermissions(null), /^Permisos sin confirmar/);
  assert.match(botPermissions({ global: 'auto', override_mode: 'ask', effective: 'ask', pause_reason: 'tres denegaciones seguidas' }), /Automático en pausa: tres denegaciones seguidas/);
  assert.equal(botPermissions({ global: 'auto', effective: 'auto' }), inheritedPermissions('auto'));
  assert.equal(botPermissions({ global: 'ask', effective: 'ask' }), inheritedPermissions('ask'));
  assert.equal(botPermissions({ global: 'auto', override_mode: 'ask', effective: 'ask' }),
    'Tiene permisos propios: te pregunta antes de actuar, salvo lo que ya permitan tus reglas (el equipo usa «Automático»).');
  assert.equal(botPermissions({ global: 'ask', override_mode: 'auto', effective: 'auto' }),
    'Tiene permisos propios: hace solo lo que se puede comprobar como seguro y te pregunta lo demás (el equipo usa «Preguntar»).');
});

test('la lista del equipo distingue conexión, carga, error, solo el principal y equipo', () => {
  assert.equal(teamListState('connecting', false, 0), 'connecting');
  assert.equal(teamListState('connecting', true, 2), 'offline');
  assert.equal(teamListState('disconnected', true, 3), 'offline');
  assert.equal(teamListState('connected', false, 0), 'loading');
  assert.equal(teamListState('connected', true, 1), 'alone');
  assert.equal(teamListState('connected', true, 0), 'alone');
  assert.equal(teamListState('connected', true, 2), 'team');
});

test('«Preparar el equipo» está en Bots y permisos y se encuentra buscando', () => {
  assert.equal(sectionForSetting('team'), 'Bots y permisos');
  const search = (query: string) => SETTINGS_PAGES.filter((page) => matchesSetting(query, page)).map((page) => page.kind);
  assert.deepEqual(search('primer equipo'), ['team']);
  assert.deepEqual(search('quien esta disponible'), ['team']);
  const pages = SETTINGS_PAGES.filter((page) => page.section === 'Bots y permisos').map((page) => page.kind);
  assert.equal(pages[0], 'team', 'la guía va antes que las plantillas compartidas y los bots');
});

function botsGallery(present: boolean) {
  const dataset: Record<string, string> = {};
  let notify: (() => void) | undefined;
  let clicks = 0;
  const button = {
    textContent: ' Bots y permisos ',
    click() {
      assert.equal(notify, undefined, 'se desconecta antes de pulsar');
      assert.equal(dataset.galleryReady, undefined);
      clicks++;
    },
  };
  const target = {
    querySelectorAll: () => present ? [button] : [{ textContent: 'General' }],
  } as unknown as HTMLElement;
  const page = Object.assign(new EventTarget(), {
    document: { documentElement: { dataset } },
    MutationObserver: class {
      callback: () => void;
      constructor(callback: () => void) { this.callback = callback; }
      observe(root: HTMLElement, options: MutationObserverInit) {
        assert.equal(root, target);
        assert.ok(options.childList && options.subtree);
        notify = this.callback;
      }
      disconnect() { notify = undefined; }
    },
  });
  openGalleryBots(target, page as unknown as typeof window);
  return {
    mutate(show: boolean) { present = show; notify?.(); },
    leave() { page.dispatchEvent(new Event('pagehide')); },
    state: () => ({ clicks, ready: dataset.galleryReady, observing: !!notify }),
  };
}

test('la galería abre Bots y permisos una sola vez si ya está montado', () => {
  const gallery = botsGallery(true);
  gallery.mutate(true);
  assert.deepEqual(gallery.state(), { clicks: 1, ready: 'true', observing: false });
});

test('la galería espera a Bots y permisos aunque Ajustes tarde más de cinco segundos', (t) => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const gallery = botsGallery(false);
  t.mock.timers.tick(20_000);
  gallery.mutate(false);
  assert.deepEqual(gallery.state(), { clicks: 0, ready: undefined, observing: true });
  gallery.mutate(true);
  gallery.mutate(true);
  assert.deepEqual(gallery.state(), { clicks: 1, ready: 'true', observing: false });
});

test('sin Bots y permisos la galería sigue pendiente y deja de observar al salir', () => {
  const gallery = botsGallery(false);
  gallery.mutate(false);
  assert.deepEqual(gallery.state(), { clicks: 0, ready: undefined, observing: true });
  gallery.leave();
  gallery.mutate(true);
  assert.deepEqual(gallery.state(), { clicks: 0, ready: undefined, observing: false });
});

test('Ajustes lleva a crear el equipo y muestra el estado y el siguiente paso de cada bot', async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  // Caché propia: otras pruebas de navegador levantan Vite a la vez sobre la misma app y, con la
  // caché compartida, una re-optimización deja sus dependencias en «504 Outdated Optimize Dep».
  const cacheDir = await mkdtemp(path.join(tmpdir(), 'omabot-team-vite-'));
  // Se borra aunque falle la creación de Vite o su cierre.
  t.after(() => rm(cacheDir, { recursive: true, force: true }));
  const vite = await createServer({
    cacheDir,
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
    logLevel: 'error',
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
    const execute = (script: string) => command('POST', '/execute/sync', { script, args: [] });
    const click = async (xpath: string) => {
      const found = await command('POST', '/element', { using: 'xpath', value: xpath });
      await command('POST', `/element/${found['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
    };
    const key = async (value: string) => command('POST', '/actions', {
      actions: [{ type: 'key', id: 'keyboard', actions: [{ type: 'keyDown', value }, { type: 'keyUp', value }] }],
    });
    const text = (selector: string) => execute(`return document.querySelector(${JSON.stringify(selector)})?.innerText ?? ''`);
    const waitText = (selector: string, pattern: RegExp) =>
      waitUntil(async () => pattern.test(await text(selector)) || null).catch(async (error) => {
        throw new Error(`${error}; ${selector}: ${JSON.stringify(await text(selector))}`);
      });
    const open = async (screen: string, state: string, extra = '') => {
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/team-gallery.html?screen=${screen}&state=${state}${extra}` });
      await waitUntil(() => execute('return document.documentElement.dataset.galleryReady === "true"'));
    };
    const fits = () => execute(`
      const root = document.scrollingElement;
      const rows = [...document.querySelectorAll('.settings .row, .settings .card, .settings footer')];
      return root.scrollWidth <= innerWidth && rows.every((el) => el.scrollWidth <= el.clientWidth + 1);
    `);
    const section = 'section[aria-label="Bots y permisos"]';

    for (const width of [1280, 480]) {
      await command('POST', '/window/rect', { width, height: 800 });
      // Solo el principal: la sección explica el vacío y ofrece la guía antes que los bots.
      await open('bots', 'solo');
      await waitText(section, /Por ahora solo está Coordi\. Abre «Preparar el equipo»/);
      assert.match(await text(`${section} li:first-child`), /^Preparar el equipo/);
      assert.match(await text(section), /Coordi\s+Principal · Claude Code\s+Disponible · Escríbele en su chat/);
      assert.equal(await fits(), true, `Bots y permisos cabe a ${width} px`);

      await click("//button[contains(@class,'row')][.//strong[normalize-space()='Preparar el equipo']]");
      await waitText('main[aria-labelledby="team-guide-title"]', /Ajustes · Bots y permisos\s+Prepara tu equipo/);
      assert.deepEqual(await execute('return window.__gallery.view()'), { kind: 'team' });
      await waitUntil(() => execute('return !document.querySelector("main[aria-labelledby=team-guide-title] fieldset").disabled'));
      const guide = await text('main[aria-labelledby="team-guide-title"]');
      assert.match(guide, /IA sugerida: Claude Code\s+Usa los permisos del equipo: hace solo lo que se puede comprobar como seguro y te pregunta lo demás\./);
      assert.doesNotMatch(guide, /Motor sugerido|Motor de prueba|modo global/);
      // Un solo encabezado visible para las propuestas; la leyenda sigue nombrando el grupo.
      assert.deepEqual(await execute(`
        const fieldset = document.querySelector('main[aria-labelledby=team-guide-title] fieldset');
        const legend = fieldset.querySelector(':scope > legend');
        const box = legend.getBoundingClientRect();
        return { legend: legend.textContent.trim(), hidden: box.width <= 1 && box.height <= 1,
          headings: [...fieldset.querySelectorAll('h2')].map((h) => h.textContent.trim()) };
      `), { legend: 'Elige una propuesta', hidden: true, headings: ['Propuestas para empezar', 'Más opciones'] });
      assert.deepEqual(await execute(`
        const heading = [...document.querySelectorAll('main[aria-labelledby=team-guide-title] fieldset h2')]
          .find((h) => h.textContent.trim() === 'Más opciones');
        return [...heading.nextElementSibling.querySelectorAll('.card h3')].map((h) => h.textContent.trim());
      `), ['Programador', 'Dr. Cascarón'], `alternativas visibles a ${width} px`);
      // El foco por programa no deja contorno; el de teclado en los controles, sí.
      assert.equal(await execute(`
        const el = document.activeElement;
        return (el.matches('.content') || el.id === 'team-guide-title') && getComputedStyle(el).outlineStyle === 'none';
      `), true, 'el destino del foco por programa no muestra contorno');
      let onAdd = false;
      for (let i = 0; i < 40 && !onAdd; i++) {
        await key('');
        assert.equal(await execute(`
          const el = document.activeElement;
          return !el.matches('button, input, select, summary, a') || getComputedStyle(el).outlineStyle !== 'none';
        `), true, `el control con foco de teclado muestra contorno (paso ${i + 1})`);
        onAdd = await execute('return document.activeElement?.textContent.trim() === "Añadir Redactor al equipo"');
      }
      assert.equal(onAdd, true, 'Tab llega a «Añadir Redactor al equipo»');
      await key('');
      await waitText('main[aria-labelledby="team-guide-title"]', /Siguiente paso: pulsa «Continuar al chat» y pide un encargo a Coordi/);
      assert.deepEqual(await execute('return window.__gallery.created'), ['bot-writer']);
      await waitText('main[aria-labelledby="team-guide-title"]', /Redactor · Ya está en tu equipo\s+Disponible · Escríbele en su chat/);
      assert.equal(await fits(), true, `la guía del equipo cabe a ${width} px`);

      // El estado sigue al daemon sin recargar.
      await execute("window.__gallery.setState('bot-writer', 'working')");
      await waitText('main[aria-labelledby="team-guide-title"]', /Trabajando · Sigue su avance en Tareas/);
      await waitText('p.permissions[data-bot="bot-writer"]',
        /^Usa los permisos del equipo: hace solo lo que se puede comprobar como seguro y te pregunta lo demás\.$/);

      // Volver con el teclado devuelve el foco a la fila que abrió la guía y Tab sigue desde ahí.
      await execute("[...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Volver a Ajustes').focus()");
      await key('');
      await waitText(section, /Cada bot indica si está disponible, trabajando o esperándote/);
      await waitUntil(() => execute('return document.activeElement?.dataset.target === "team" || null'));
      assert.notEqual(await execute('return getComputedStyle(document.activeElement).outlineStyle'), 'none');
      await key('');
      assert.equal(await execute('return document.activeElement?.dataset.target'), 'sharing', 'Tab sigue por la fila siguiente');
      await waitText(section, /Redactor\s+Redactor · Claude Code\s+Trabajando · Sigue su avance/);
      await execute("window.__gallery.setState('bot-writer', 'waiting_approval')");
      await waitText(section, /Redactor\s+Redactor · Claude Code\s+Espera tu decisión · Respóndele en «Te necesita»/);
      assert.equal(await fits(), true, `Bots y permisos con equipo cabe a ${width} px`);
    }

    // Buscar desde Ajustes también lleva a la guía.
    await command('POST', '/window/rect', { width: 1280, height: 800 });
    await open('bots', 'equipo');
    await waitText(section, /Investigador\s+Investigador · Claude Code\s+Trabajando/);
    await waitText(section, /Programador\s+Programador · Claude Code\s+Espera tu decisión/);
    await execute("const input=document.querySelector('input[type=search]'); input.value='primer equipo'; input.dispatchEvent(new Event('input',{bubbles:true}))");
    await waitText('.settings .content', /Resultados de búsqueda[\s\S]*Preparar el equipo/);
    await click("//button[contains(@class,'row')][.//strong[normalize-space()='Preparar el equipo']]");
    await waitText('main[aria-labelledby="team-guide-title"]', /Prepara tu equipo/);

    // Permisos efectivos de un bot existente: una excepción propia no se confunde con lo heredado.
    const writerPermissions = 'p.permissions[data-bot="bot-redactor"]';
    await open('team', 'equipo', '&global=auto&bot=ask');
    await waitText(writerPermissions,
      /^Tiene permisos propios: te pregunta antes de actuar, salvo lo que ya permitan tus reglas \(el equipo usa «Automático»\)\.$/);
    await waitText('main[aria-labelledby="team-guide-title"]',
      /Asistente[\s\S]*Usa los permisos del equipo: hace solo lo que se puede comprobar como seguro/);
    await open('team', 'equipo', '&global=ask&bot=auto');
    await waitText(writerPermissions,
      /^Tiene permisos propios: hace solo lo que se puede comprobar como seguro y te pregunta lo demás \(el equipo usa «Preguntar»\)\.$/);
    await waitText('main[aria-labelledby="team-guide-title"]',
      /Asistente[\s\S]*Usa los permisos del equipo: te pregunta antes de actuar, salvo lo que ya permitan tus reglas\./);
    // La línea heredada es solo de las altas nuevas: una tarjeta con bot existente no la repite.
    assert.equal(await execute(`
      const card = document.querySelector('${writerPermissions}').closest('.card');
      return card.querySelectorAll('p.permissions').length === 1 && !card.querySelector('[data-proposal]') && !/IA sugerida|Usa los permisos del equipo/.test(card.innerText);
    `), true);
    // El principal que coincide por plantilla o por nombre también muestra su modo, sin quedarse comprobando.
    for (const match of ['&principal=writer', '&nombre=Redactor']) {
      await open('team', 'solo', `${match}&global=auto&bot=ask`);
      await waitText('p.permissions[data-bot="bot-coordi"]',
        /^Tiene permisos propios: te pregunta antes de actuar, salvo lo que ya permitan tus reglas \(el equipo usa «Automático»\)\.$/);
      const card = await execute("return document.querySelector('p.permissions[data-bot=\"bot-coordi\"]').closest('.card').innerText");
      assert.match(card, /^Redactor/, match);
      assert.doesNotMatch(card, /Usa los permisos del equipo|IA sugerida|Comprobando/, match);
    }
    await open('team', 'equipo', '&bot=error');
    await waitText(writerPermissions, /^Permisos sin confirmar: no se pudieron leer\. Revísalos en su ficha\.$/);

    // Carga y error: la sección lo dice y no da a ningún bot por disponible.
    await open('bots', 'cargando');
    await waitText(section, /Cargando el equipo…/);
    assert.doesNotMatch(await text(section), /Disponible/);
    await open('bots', 'sin-conexion');
    await waitText(section, /Sin conexión con omabotd: el estado de los bots no está al día/);
    assert.doesNotMatch(await text(section), /Disponible/);
    assert.equal(await execute('return document.querySelector(".section-head .create").disabled'), true);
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
