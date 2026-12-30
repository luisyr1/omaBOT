// Recorrido del primer encargo (#760) con la app real y el puente Tauri simulado
// (`e2e/journey-gallery.html`): del equipo recién preparado al chat sin repositorio, encargo a
// Coordi, quién lo recibe, seguimiento en Tareas y resultado. Simulación en Chromium: no es la
// ventana Tauri instalada ni arranca omabotd.
// Con OMABOT_JOURNEY_CAPTURES=<carpeta> guarda capturas de cada paso a 1280 y a 480 px.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const REQUEST = 'Resume en tres puntos la reunión de ayer';

// `recorrido`: la persona sigue el encargo en Tareas y ve el resultado allí.
// `resultado-en-chat`: el resultado llega mientras está en el chat y el pie la lleva a él.
const SCENARIOS = {
  teclado: 'solo teclado del primer mensaje al permiso individual con el atajo a',
  'teclado-boton': 'solo teclado del primer mensaje al permiso individual con Intro en el botón',
  reacciones: 'la mascota de bienvenida refleja el estado de Coordi sin recortes',
  continua: 'de la guía a Resultado con una sola alta y una respuesta',
  // `continua-corte`: como `continua`, pero la entrega llega con la conexión cortada.
  'continua-corte': 'de la guía a Resultado con un corte durante la entrega',
  paleta: 'la paleta solo abre el mensaje de la búsqueda vigente con Intro y clic',
  recorrido: 'del equipo al resultado sin ayuda',
  'resultado-en-chat': 'el resultado que llega en el chat se cuenta hasta verlo',
  // `reconexion`: el fin llega con la conexión cortada; al reconectar, la lectura manda.
  reconexion: 'el fin perdido en un corte aparece al reconectar',
  // `primera-pregunta`: Redactor pregunta a mitad del encargo; se contesta en «Te necesita» y sigue.
  'primera-pregunta': 'la primera pregunta de un bot se contesta y el encargo continúa',
  // `primer-permiso`: Redactor pide permiso; se entiende cada opción y se ve su resultado.
  'primer-permiso': 'la primera petición de permiso se entiende, se decide y el encargo continúa',
  'permisos-agrupados': 'los permisos agrupados solo alcanzan la selección presentada',
  'contador-reiniciado': 'el segundo clic cercano con contador reiniciado deja pendiente la siguiente petición',
  // `primer-fallo`: Redactor falla durante un corte; «Te necesita» dice quién, por qué y cómo seguir.
  'primer-fallo': 'el primer encargo fallido se entiende y se sigue sin duplicar nada',
  // `alta-*`: tras la primera alta, «Continuar al chat» se ve y tiene el foco sin desplazar nada.
  'alta-intro': 'tras la primera alta, Intro en «Continuar al chat» abre el chat con Coordi',
  'alta-clic': 'tras la primera alta, un clic en «Continuar al chat» abre el chat con Coordi',
  // `informe-teclado`: Intro en «Ver el informe en Tareas» deja el foco visible en «Resultado».
  'informe-teclado': 'Intro en «Ver el informe en Tareas» lleva el foco al Resultado y no lo roba después',
  // `informe-lento`: con la lectura del informe retenida, respeta el foco elegido, olvida la
  // petición al salir de la tarea y conserva un foco visible al reintentar.
  'informe-lento': 'con el informe lento, el foco es de la persona, no salta al volver y se ve al reintentar',
  // `permiso-informe-teclado`: como `teclado` y, tras el permiso, Resultado y vuelta al chat.
  'permiso-informe-teclado': 'solo teclado del primer permiso al Resultado y de vuelta al chat sin envíos extra',
  // `sin-motores`: bienvenida con el catálogo vacío; «Volver a comprobar» y «Saltar» con teclado.
  'sin-motores': 'sin motores, la bienvenida guía y deja comprobar otra vez y saltar solo con teclado',
  // `sesion-recuperada`: Claude Code sin sesión; tras iniciarla fuera, «Volver a comprobar» desbloquea la guía.
  'sesion-recuperada': 'tras iniciar sesión en el primer motor, la bienvenida se completa solo con teclado sin reiniciar',
  // `ollama-sin-modelo`: Ollama disponible sin modelos; no se da por lista hasta descargar uno fuera.
  'ollama-sin-modelo': 'con Ollama sin modelos no se da a Coordi por listo y, al descargar uno, la bienvenida se completa solo con teclado',
  // `clave-*`: el llavero falla al guardar la clave de OpenAI en la bienvenida; se sigue
  // reintentando (`clave-reintento`) o eligiendo Claude Code (`clave-otro-motor`). Solo teclado.
  'clave-reintento': 'si el llavero falla al guardar la clave, se reintenta desde el campo y la bienvenida se completa solo con teclado',
  'clave-otro-motor': 'si el llavero falla al guardar la clave, se elige otra IA y la bienvenida se completa solo con teclado',
  // `alta-corte`: el corte se come la respuesta del alta; al reconectar se retoma sin otra alta y, al
  // reabrir la app, el equipo sigue en el lateral. Solo teclado.
  'alta-corte': 'tras un corte en la primera alta se retoma sin duplicar y al reabrir el equipo sigue en el lateral, solo con teclado',
  // `envio-corte`: el corte llega antes del acuse del primer encargo, perdido (se reenvía con
  // teclado) o ya recibido (lo confirma el historial por su `client_id`). Solo teclado.
  'envio-corte': 'tras un corte al enviar el primer encargo, aparece una sola vez al reconectar, solo con teclado',
  // `envio-corte-cierre`: como `envio-corte` (recibido), pero Coordi delega y Redactor entrega
  // durante el corte; al reconectar solo hay lecturas, ningún evento.
  'envio-corte-cierre': 'la delegación que termina durante el corte del primer envío se recupera al reconectar, solo con teclado',
  // `envio-corte-descartar`: «Descartar» el envío perdido deja el foco en el campo, no en la página.
  'envio-corte-descartar': 'tras un corte al enviar el primer encargo, «Descartar» lo quita y el foco sigue visible, solo con teclado',
  // `envio-corte-repetido`: tras el corte, el encargo sale una vez aunque se pulse dos veces Intro
  // con el reenvío en vuelo (`doble`), aunque el evento y el historial lo traigan a la vez (`eco`) o
  // aunque se recargue la app con el envío aún en la bandeja (`recarga`).
  'envio-corte-repetido': 'tras un corte, el primer encargo sale una vez con doble Intro, eco del evento o recarga, solo con teclado',
  // `turno-fallo`: tras la bienvenida, el primer turno de Coordi falla en el motor antes de escribir
  // (`motor`, con doble Intro en «Reintentar») o tras un trozo de respuesta (`parcial`); se anuncia,
  // el borrador y el foco siguen y «Reintentar» trae la respuesta una vez. Solo teclado.
  'turno-fallo': 'tras la bienvenida, si el primer turno de Coordi falla, se anuncia y se reintenta una vez sin perder borrador ni foco, solo con teclado',
  // `turno-fallo-corte`: el socket cae durante el primer turno y este falla en el corte; al
  // reconectar, el historial trae el aviso, se anuncia y se reintenta. Solo teclado.
  'turno-fallo-corte': 'tras la bienvenida, si el primer turno de Coordi falla durante un corte, al reconectar se reintenta sin perder borrador ni foco, solo con teclado',
  // `pendiente-*`: un secreto o una pregunta normal, en el chat y en «Te necesita»: doble Intro,
  // error, corte, Escape y reintento. El valor del secreto no puede verse ni anunciarse. Solo teclado.
  'pendiente-secreto': 'un secreto se entrega una vez tras un error y un corte, sin verse ni perder el foco, solo con teclado',
  'pendiente-pregunta': 'una pregunta se responde una vez tras un error y un corte, sin perder lo escrito ni el foco, solo con teclado',
  // `pr-listo`: de Tareas a la tarjeta «PR listo», con commits nuevos mientras se mira, al confirmar
  // y al aprobar. Nunca se fusiona una cabecera caducada y el foco no se pierde. Solo teclado.
  'pr-listo': 'el PR listo se lee desde Tareas y, si cambia su SHA, se avisa, no se aprueba el caducado y el foco sigue, solo con teclado',
  // `alta-ajustes`: «Nuevo agente» en Ajustes, con el nombre vacío, un rechazo de `create_bot` con
  // doble Intro y el reintento. Nada de lo escrito se pierde y el foco no cae a la página. Solo teclado.
  'alta-ajustes': 'el alta de un agente desde Ajustes conserva formulario y foco tras un error y se completa una vez, solo con teclado',
  // `alta-ajustes-corte`: la conexión cae con el alta en vuelo, primero perdida (el reintento la crea)
  // y después ya guardada (el reintento la encuentra y abre su chat, sin otra alta). Solo teclado.
  'alta-ajustes-corte': 'tras un corte al crear un agente desde Ajustes, reintentar no lo duplica ni pierde formulario o foco, solo con teclado',
  // `retirada-ajustes`: «Retirar del equipo» con un rechazo, un corte que la pierde, otro que se come
  // la respuesta, un acuse perdido sin corte y la ficha cerrada antes de terminar. Solo teclado.
  'retirada-ajustes': 'retirar un agente desde Ajustes se pide una vez, se recupera de errores y cortes y deja el foco a la vista, solo con teclado',
} as const;

const onlyScenario = process.env.OMABOT_JOURNEY_SCENARIO;
for (const [width, height] of [[1280, 800], [480, 800]] as const) for (const scenario of Object.keys(SCENARIOS) as (keyof typeof SCENARIOS)[]) {
  if (onlyScenario && scenario !== onlyScenario) continue;
  test(`Primer encargo a ${width} px: ${SCENARIOS[scenario]}`, { timeout: 120_000 }, async (t) => {
    if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
      || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
      t.skip('Chromium y ChromeDriver no están instalados');
      return;
    }
    const captures = process.env.OMABOT_JOURNEY_CAPTURES;
    // Caché propia: otras pruebas de navegador regeneran la compartida con otra configuración.
    const cacheDir = await mkdtemp(path.join(tmpdir(), 'omabot-journey-vite-'));
    t.after(() => rm(cacheDir, { recursive: true, force: true }));
    const vite = await createServer({
      cacheDir,
      appType: scenario === 'paleta' ? 'custom' : 'spa',
      server: { host: '127.0.0.1', port: 0, strictPort: false },
      optimizeDeps: { noDiscovery: true, include: [] },
    });
    if (scenario === 'paleta') {
      // Página aislada, sin arrancar la app ni el puente de la galería.
      vite.middlewares.use('/paleta', (_req, res) => {
        res.setHeader('Content-Type', 'text/html; charset=utf-8');
        res.end('<!doctype html><html lang="es"><link rel="stylesheet" href="/src/app.css"><body></body></html>');
      });
    }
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
          prefs: { 'intl.accept_languages': 'es-ES,es' },
          args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars', `--window-size=${width},${height}`],
        } } },
      });
      session = created.sessionId;
      const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${session}${route}`, body);
      const execute = (script: string, args: unknown[] = []) => command('POST', '/execute/sync', { script, args });
      const keyboard = scenario === 'teclado' || scenario === 'teclado-boton' || scenario === 'informe-teclado' || scenario === 'informe-lento'
        || scenario === 'permiso-informe-teclado' || scenario === 'sin-motores' || scenario === 'sesion-recuperada'
        || scenario === 'ollama-sin-modelo' || scenario.startsWith('clave-') || scenario === 'alta-corte' || scenario.startsWith('envio-corte')
        || scenario.startsWith('turno-fallo') || scenario.startsWith('pendiente-') || scenario === 'pr-listo'
        || scenario.startsWith('alta-ajustes') || scenario === 'retirada-ajustes';
      // De la guía a Resultado en una sola sesión, con o sin corte durante la entrega.
      const continuous = scenario === 'continua' || scenario === 'continua-corte';
      const firstAddition = scenario === 'alta-intro' || scenario === 'alta-clic';
      if (scenario === 'paleta' || continuous || scenario === 'reacciones' || keyboard || firstAddition) {
        await command('POST', '/goog/cdp/execute', {
          cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height, deviceScaleFactor: 1, mobile: false },
        });
      }
      if (scenario === 'paleta') {
        for (const method of ['enter', 'click']) {
          await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/paleta` });
          assert.equal(await execute('return innerWidth'), width);
          const result = await command('POST', '/execute/async', {
            script: `const [method, done] = arguments;
              import('/e2e/palette-first-result.ts')
                .then(({ checkPaletteFirstResult }) => checkPaletteFirstResult(document.body, method))
                .then(() => done(true), error => done(String(error)));`,
            args: [method],
          });
          assert.equal(result, true, `Paleta (${method}): ${result}`);
        }
        return;
      }
      const settle = () => command('POST', '/execute/async', {
        script: 'const done = arguments[arguments.length - 1]; requestAnimationFrame(() => requestAnimationFrame(() => done(true)));', args: [],
      });
      /** Entre dos decisiones hace falta medio segundo, como haría una persona. */
      const pause = () => new Promise((resolve) => setTimeout(resolve, 600));
      let shots = 0;
      const capture = async (name: string) => {
        if (!captures) return;
        await settle();
        await mkdir(captures, { recursive: true });
        shots += 1;
        const prefix = scenario === 'recorrido' ? 'primer-encargo' : scenario;
        await writeFile(path.join(captures, `${prefix}-${String(shots).padStart(2, '0')}-${name}-${width}.png`),
          Buffer.from(await command('GET', '/screenshot'), 'base64'));
      };
      /** Pulsa como la persona: el elemento visible cuyo texto o nombre accesible empieza por `label`. */
      const click = async (selector: string, label: string) => {
        const id = await waitUntil(async () => {
          const found = await execute(`
            const [selector, label] = arguments;
            const visible = (el) => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0
              && r.right > 0 && r.left < innerWidth && !el.closest('[inert]'); };
            return [...document.querySelectorAll(selector)].find((el) => visible(el) && !el.disabled
              && ((el.getAttribute('aria-label') ?? '').startsWith(label) || el.textContent.trim().startsWith(label))) ?? null;`,
          [selector, label]);
          return found ? found[ELEMENT] : null;
        }, driver, () => execute(`return document.querySelector('main, .main-content')?.innerText.slice(0, 600)`));
        await command('POST', `/element/${id}/click`, {});
        await settle();
      };
      const text = () => execute('return document.querySelector(".main-content").innerText');
      // Lo que vería la persona se apunta y se comprueba al final, para capturar el recorrido entero.
      const problems: string[] = [];
      const expect = (ok: unknown, problem: string) => {
        if (ok) return;
        problems.push(problem);
        // A la vista aunque un paso posterior corte el recorrido antes de comprobar la lista.
        t.diagnostic(problem);
      };
      /** Pie de la barra y globo de «Tareas» (0 si no hay globo). */
      const counters = () => execute(`
        const rail = [...document.querySelectorAll('.rail-item')].find((b) => (b.getAttribute('aria-label') ?? '').startsWith('Tareas'));
        return { footer: document.querySelector('.foot .line')?.textContent.trim(),
          badge: Number(rail?.querySelector('.rail-count')?.textContent ?? 0), label: rail?.getAttribute('aria-label') };`);
      /**
       * Pie y globo tal como los ve la persona: en estrecho abre el menú para leerlos (y lo cierra
       * después); el pie tiene que verse entero dentro de la ventana.
       */
      const indicators = async (name?: string) => {
        const narrow = width < 720;
        if (narrow) await click('button.nav-toggle', 'Menú');
        const value = await counters();
        // El pie y el globo (si lo hay) tienen que verse de verdad: dentro de la ventana, con tamaño,
        // sin ocultar por estilo y fuera de zonas inertes.
        const seen = await execute(`
          const shown = (el) => { if (!el) return false; const r = el.getBoundingClientRect(); const s = getComputedStyle(el);
            return r.width > 0 && r.height > 0 && r.top >= 0 && r.bottom <= innerHeight + 1 && r.left >= 0 && r.right <= innerWidth + 1
              && s.visibility !== 'hidden' && Number(s.opacity) > 0 && !el.closest('[inert]'); };
          const l = document.querySelector('.foot .line');
          const rail = [...document.querySelectorAll('.rail-item')].find((b) => (b.getAttribute('aria-label') ?? '').startsWith('Tareas'));
          const badge = rail?.querySelector('.rail-count');
          return shown(l) && l.scrollHeight <= l.clientHeight + 1 && l.scrollWidth <= l.clientWidth + 1
            && (!badge || shown(badge));`);
        if (name) await capture(name);
        if (narrow) await click('button.nav-toggle', 'Cerrar menú');
        return { ...value, seen };
      };
      /**
       * La tarjeta del encargo en el chat: lo visible (una línea con quién, qué y estado y un solo
       * título), lo que anuncia el lector de pantalla y si cabe en la ventana.
       */
      const dispatchLine = () => execute(`
        const msg = document.querySelector('.dispatch-msg');
        const badge = msg?.querySelector('.dispatch-badge');
        const state = msg?.querySelector('.dispatch-state');
        if (!msg || !badge || !state) return null;
        const r = state.getBoundingClientRect();
        const announced = document.getElementById(badge.getAttribute('aria-describedby') ?? '');
        return { text: state.textContent.replace(/\\s+/g, ' ').trim(),
          visible: msg.innerText.replace(/\\s+/g, ' ').trim(),
          titles: msg.innerText.split('Resumir la reunión de ayer').length - 1,
          label: badge.getAttribute('aria-label'),
          live: announced === state && state.getAttribute('aria-live') === 'polite' && state.getAttribute('aria-atomic') === 'true',
          fits: msg.scrollWidth <= msg.clientWidth + 1 && r.left >= 0 && r.right <= innerWidth + 1 };`);
      /** Texto visible de «Ahora mismo» en el panel derecho, hasta el siguiente apartado. */
      const nowPanel = (): Promise<string | null> => execute(`
        const aside = document.getElementById('right-panel');
        const heading = [...(aside?.querySelectorAll('h3') ?? [])].find((h) => h.textContent.trim() === 'Ahora mismo');
        if (!heading) return null;
        let out = '';
        for (let el = heading.nextElementSibling; el && el.tagName !== 'H3'; el = el.nextElementSibling) out += el.innerText + '\\n';
        return out.replace(/[ \\t]+/g, ' ').trim();`);
      /** «Te necesita» del panel: su texto visible y cuántas listas tiene (vacías o numeradas). */
      const attentionPanel = (): Promise<{ text: string; lists: number; emptyLists: number; numbered: number }> => execute(`
        const inbox = document.querySelector('#right-panel section.inbox');
        const lists = [...(document.getElementById('right-panel')?.querySelectorAll('ul, ol') ?? [])];
        return { text: (inbox?.innerText ?? '').replace(/\\s+/g, ' ').trim(),
          lists: inbox?.querySelectorAll('ul, ol').length ?? 0,
          emptyLists: lists.filter((l) => !l.querySelector('li')).length,
          numbered: lists.filter((l) => l.tagName === 'OL').length };`);
      const finish = () => command('POST', '/execute/async', {
        script: 'const done = arguments[arguments.length - 1]; window.__journey.finish().then(() => done(true), (e) => done(String(e)));', args: [],
      });

      // Ayudantes de «Te necesita» para `primera-pregunta` y `primer-permiso`.
        const journey = (call: string) => execute(`return window.__journey.${call}`);
        /** Las líneas de la cabecera de «Te necesita», separadas por « | ». */
        const head = (): Promise<string> => execute(`return [...document.querySelectorAll('#right-panel section.inbox header .sub')]
          .map((p) => p.innerText.replace(/\\s+/g, ' ').trim()).join(' | ')`);
        /** Una petición de la bandeja tal como se ve: tipo, quién y qué, si cabe y sus botones. */
        type Shown = { kind: string; title: string; fits: boolean; selected: boolean; focused: boolean; inView: boolean;
          buttons: { text: string; disabled: boolean }[]; detail: string };
        const item = (id: string): Promise<Shown | null> => execute(`
          const li = document.querySelector('#right-panel li[data-attention-key="question:' + arguments[0] + '"]');
          if (!li) return null;
          const title = li.querySelector('.title');
          const r = title.getBoundingClientRect();
          const main = li.querySelector('button.main').getBoundingClientRect();
          // Las pestañas fijas del panel también tapan: la tarjeta empieza por debajo.
          const tabs = document.querySelector('#right-panel .top')?.getBoundingClientRect().bottom ?? 0;
          return { kind: li.querySelector('.kind')?.textContent.trim() ?? '', title: title.textContent.trim(),
            selected: li.getAttribute('aria-current') === 'true', focused: document.activeElement === li.querySelector('button.main'),
            inView: li.getBoundingClientRect().top >= tabs && main.bottom <= innerHeight + 1,
            fits: title.scrollWidth <= title.clientWidth + 1 && r.left >= 0 && r.right <= innerWidth + 1,
            detail: (li.querySelector('.detail')?.innerText ?? '').replace(/\\s+/g, ' ').trim(),
            buttons: [...li.querySelectorAll('.actions button, form button')].map((b) => ({ text: b.textContent.replace(/\\s+/g, ' ').trim(), disabled: b.disabled })) };`, [id]);
        const reads = (): Promise<number> => execute(`return window.__journey.requests.filter((r) => r === 'attention').length`);
        /** Espera corta que no falla: devuelve lo último que vio (para apuntarlo si no cuadra). */
        const soon = async <T>(probe: () => Promise<T>, ok: (value: T) => boolean): Promise<T> => {
          const deadline = Date.now() + 2_000;
          let value = await probe();
          while (!ok(value) && Date.now() < deadline) {
            await new Promise((resolve) => setTimeout(resolve, 50));
            value = await probe();
          }
          return value;
        };
        /**
         * Captura con «Te necesita» (o «Ahora mismo») arriba del panel; con `focus`, tal como lo
         * dejó la app al llevar el foco.
         */
        const shot = async (name: string, section: 'inbox' | 'now' | 'focus' = 'inbox') => {
          // «Te necesita» va primero: el panel, arriba del todo (las pestañas fijas taparían la cabecera).
          if (section !== 'focus') await execute(`if (arguments[0] === 'now') {
              [...document.querySelectorAll('#right-panel h3')].find((h) => h.textContent.trim() === 'Ahora mismo')?.scrollIntoView({ block: 'start' });
            } else {
              for (let el = document.querySelector('#right-panel section.inbox'); el; el = el.parentElement) el.scrollTop = 0;
            }
            return true;`, [section]);
          await capture(name);
        };
        const calls = (): Promise<number> => execute(`return window.__journey.requests.filter((r) => r === 'answer_question').length`);
        const alertText = (): Promise<string> => execute(`return document.querySelector('#right-panel section.inbox [role="alert"]')?.textContent.trim() ?? ''`);
        /** Pulsa una tecla en la lista de «Te necesita», como la persona con el foco en ella. */
        /** Con `repeat`, como la repetición de una tecla mantenida. */
        const press = (key: string, repeat = false) => execute(`document.querySelector('#right-panel ul.list').dispatchEvent(new KeyboardEvent('keydown', { key: arguments[0], repeat: arguments[1], bubbles: true, cancelable: true }));
            return true;`, [key, repeat]);

      /**
       * `primera-pregunta`: de la primera pregunta de Redactor, a mitad del encargo, a contestarla
       * en «Te necesita» y ver que el encargo sigue. Las esperas dependen solo de la galería y lo
       * que vería la persona se apunta en `problems`: así el recorrido se completa (y captura)
       * también con una app que aún no lo hace bien.
       */
      async function firstQuestion() {
        const ASK = 'pregunta-asistentes';
        const OTHER = 'pregunta-sala';
        const answerButton = `#right-panel li[data-attention-key="question:${ASK}"] .actions button`;

        await click('#right-panel-toggle', 'Panel del bot');
        await click('#right-panel [role="tab"]', 'Te necesita');
        await waitUntil(async () => (await nowPanel())?.includes('Redactor trabaja en') || null, driver, nowPanel);

        // Vacío: lo dice una vez, sin lista.
        const empty = await soon(attentionPanel, (v) => v.text === 'Te necesita Nada pendiente. Avisos');
        await shot('vacio');
        expect(empty.text === 'Te necesita Nada pendiente. Avisos' && empty.lists === 0, `vacío: «${empty.text}» con ${empty.lists} listas`);

        // Error al leer: no puede decir «Nada pendiente», porque podría haber peticiones sin ver.
        await journey('failAttention(true)');
        const before = await reads();
        await journey('attentionChanged()');
        await waitUntil(async () => (await reads()) > before || null, driver, reads);
        const failed = await soon(head, (h) => h.includes('No se pudo leer'));
        await shot('error-lectura');
        expect(failed === 'No se pudo leer lo pendiente. | Puede haber peticiones sin ver. Reintentar',
          `con la lectura de «Te necesita» fallida, la cabecera dice «${failed}»`);

        // Carga: «Reintentar» vuelve a leer y, mientras tanto, lo dice.
        await journey('holdAttention(true)');
        await journey('failAttention(false)');
        const retry = await execute(`return [...document.querySelectorAll('#right-panel section.inbox button')].some((b) => b.textContent.trim() === 'Reintentar')`);
        expect(retry, 'tras un error de lectura no hay «Reintentar» en «Te necesita»');
        if (retry) await click('#right-panel section.inbox button', 'Reintentar');
        else await journey('attentionChanged()');
        await waitUntil(async () => (await journey('attentionWaiting')) > 0 || null, driver, head);
        const loading = await soon(head, (h) => h.startsWith('Cargando'));
        await shot('cargando');
        expect(loading === 'Cargando lo pendiente…', `mientras lee «Te necesita», la cabecera dice «${loading}»`);
        await journey('holdAttention(false)');
        await waitUntil(async () => (await head()) === 'Nada pendiente.' || null, driver, head);

        // Llega otra petición (de Coordi) y la primera pregunta de Redactor durante un corte: al
        // reconectar, la lectura la trae aunque su evento se perdiera.
        await journey('askOther()');
        await waitUntil(() => item(OTHER), driver, attentionPanel);
        await journey('askOffline()');
        const asked = await waitUntil(() => item(ASK), driver, attentionPanel);
        await waitUntil(async () => (await head()).startsWith('2 cosas pendientes') || null, driver, head);
        // Quién pregunta y qué falta, y en «Ahora mismo», que el encargo espera esa respuesta.
        expect(asked.kind === 'Pregunta' && asked.title === '«Redactor»: ¿Incluyo la lista de asistentes?' && asked.fits,
          `la pregunta se ve como «${asked.kind} · ${asked.title}»${asked.fits ? '' : ', cortada'}`);
        // La de Coordi va primero y es la elegida: la de Redactor aún no enseña sus respuestas.
        expect(!asked.selected && (await item(OTHER))?.selected, 'la petición elegida al llegar no es la de Coordi, la primera');
        const waiting = await soon(nowPanel, (v) => !!v?.includes('espera tu respuesta'));
        // El pie nombra lo que antes era «+1»: el bot que trabaja.
        const pending = await soon(counters, (v) => !!v.footer?.includes('trabajando'));
        expect(pending.footer === '2 preguntas pendientes · 1 bot trabajando', `el pie dice «${pending.footer}»`);
        await shot('pendiente');
        if (width < 720) await shot('pendiente-ahora-mismo', 'now');
        expect(/^Redactor espera tu respuesta para seguir con «Resumir la reunión de ayer»: la tienes en «Te necesita»\.\s*Responder ahora\s*Terminó un turno/.test(waiting ?? '')
          && !(waiting ?? '').includes('Seguir en Tareas'),
          `«Ahora mismo» no lleva a responder: «${(waiting ?? '').replace(/\s+/g, ' ')}»`);
        // «Responder ahora» elige la pregunta de Redactor (no la de Coordi), la enseña y le da el
        // foco, sin responder nada.
        assert.equal(await execute(`return [...document.querySelectorAll('#right-panel button')]
          .find((b) => b.textContent.trim() === 'Responder ahora')?.getAttribute('aria-label') ?? null`),
        'Responder ahora a Redactor: ir a su pregunta en «Te necesita»');
        await click('#right-panel button', 'Responder ahora');
        const chosen = await waitUntil(async () => {
          const value = await item(ASK);
          return value?.selected && value.focused ? value : null;
        }, driver, () => item(ASK));
        await shot('responder-ahora', 'focus');
        expect(chosen.inView, 'tras «Responder ahora» la pregunta de Redactor no se ve');
        expect(chosen.buttons.some((b) => b.text === '1 Sí' && !b.disabled), 'la pregunta elegida no ofrece «Sí»');
        expect(!(await item(OTHER))?.selected, 'tras «Responder ahora» sigue elegida la de Coordi');
        assert.deepEqual(await journey('answers'), [], '«Responder ahora» no responde por la persona');
        assert.equal((await item(OTHER)) !== null, true, 'la de Coordi sigue pendiente');
        // En estrecho, el pie está en el menú: se abre para capturarlo entero.
        if (width < 720) {
          await click('#right-panel button', 'Plegar panel derecho');
          const seen = await indicators('pie-preguntas');
          expect(seen.seen && seen.footer === '2 preguntas pendientes · 1 bot trabajando', `a 480, el pie no se ve entero: «${seen.footer}»`);
          await click('#right-panel-toggle', 'Panel del bot');
          await click('#right-panel [role="tab"]', 'Te necesita');
          await click('#right-panel button', 'Responder ahora');
          await waitUntil(async () => (await item(ASK))?.selected || null, driver, () => item(ASK));
        }

        // Sin conexión: las dos siguen a la vista, sin poder contestarlas, y la cabecera lo explica.
        await journey('connection("disconnected")');
        await waitUntil(async () => (await nowPanel())?.includes('Sin conexión') || null, driver, nowPanel);
        const offlineHead = await head();
        const offlineAsk = await item(ASK);
        await shot('sin-conexion');
        expect(offlineHead === '2 cosas pendientes · Sin conexión con omabotd: podrás responder al reconectar.',
          `sin conexión, la cabecera dice «${offlineHead}»`);
        // La de Redactor está vinculada a su encargo: abre la tarea, no el chat.
        expect(!!offlineAsk && offlineAsk.buttons.filter((b) => b.text !== 'Abrir chat' && b.text !== 'Ver tarea').every((b) => b.disabled),
          'sin conexión se puede pulsar una respuesta');
        expect(!!offlineAsk?.buttons.some((b) => b.text === 'Ver tarea'), 'la pregunta del encargo no lleva a su tarea');
        expect(!!(await item(OTHER)), 'sin conexión desaparece la petición de Coordi');
        // Los atajos de teclado tampoco envían nada: los botones apagados no bastan.
        const callsBefore = await calls();
        for (const key of ['1', 'a', 's']) await press(key);
        await settle();
        assert.equal(await calls(), callsBefore, 'sin conexión, un atajo de teclado envía una respuesta');
        expect((await alertText()).startsWith('Sin conexión con omabotd: no se ha enviado nada'),
          `sin conexión, el atajo no lo explica: «${await alertText()}»`);
        await journey('connection("connected")');
        await waitUntil(async () => (await head()) === '2 cosas pendientes' || null, driver, head);
        expect(!(await alertText()), `al reconectar sigue el aviso de antes: «${await alertText()}»`);

        // Error al responder con texto propio: lo dice, la pregunta sigue y no cuenta como
        // respondida. Lo escrito es de esa pregunta: al elegir otra no aparece ni se le envía.
        const DRAFT = 'Solo los que asistieron';
        const replyField = (id: string) => `#right-panel form[data-reply-for="question:${id}"] input`;
        await execute(`const input = document.querySelector(arguments[0]);
          input.focus(); input.value = arguments[1]; input.dispatchEvent(new Event('input', { bubbles: true })); return true;`,
        [replyField(ASK), DRAFT]);
        await journey('failAnswer(true)');
        await click(`#right-panel form[data-reply-for="question:${ASK}"] button`, 'Responder');
        const alert: string = await waitUntil(async () => (await alertText()).startsWith('No se pudo') ? alertText() : null, driver, attentionPanel);
        await shot('error-respuesta');
        expect(/Sigue pendiente/.test(alert), `el error al responder dice «${alert}»`);
        expect(!!(await item(ASK)), 'tras fallar la respuesta, la pregunta desaparece');
        assert.deepEqual(await journey('answers'), [], 'una respuesta fallida no cuenta');
        // Con otra lectura ya en curso, la de después del fallo se aplaza: sin ella no se puede
        // afirmar que sigue pendiente.
        await journey('holdAttention(true)');
        await journey('attentionChanged()');
        await waitUntil(async () => (await journey('attentionWaiting')) > 0 || null, driver, head);
        await click(answerButton, '1 Sí');
        const unsure: string = await waitUntil(async () => {
          const value = await alertText();
          return value.startsWith('No se pudo') && value !== alert ? value : null;
        }, driver, alertText);
        expect(/No se sabe si llegó/.test(unsure), `con la lectura sin confirmar, el error dice «${unsure}»`);
        await journey('holdAttention(false)');
        await waitUntil(async () => (await head()) === '2 cosas pendientes' || null, driver, head);
        await journey('failAnswer(false)');
        // Cambio manual a la de Coordi: su campo está vacío y el texto de Redactor no se le envía.
        await click(`#right-panel li[data-attention-key="question:${OTHER}"] button.main`, '');
        await waitUntil(async () => (await item(OTHER))?.selected || null, driver, () => item(OTHER));
        const otherDraft: string | null = await execute(`return document.querySelector(arguments[0])?.value ?? null`, [replyField(OTHER)]);
        expect(otherDraft === '', `al elegir la de Coordi, su respuesta lleva «${otherDraft}»`);
        assert.equal(await execute(`return document.querySelector(arguments[0])?.disabled ?? null`,
          [`#right-panel form[data-reply-for="question:${OTHER}"] button[type="submit"]`]), true,
        'la de Coordi puede enviar el texto escrito para Redactor');
        // De vuelta a la de Redactor, lo escrito sigue ahí (no se perdió con el fallo).
        await click(`#right-panel li[data-attention-key="question:${ASK}"] button.main`, '');
        await waitUntil(async () => (await item(ASK))?.selected || null, driver, () => item(ASK));
        const kept: string | null = await execute(`return document.querySelector(arguments[0])?.value ?? null`, [replyField(ASK)]);
        expect(kept === DRAFT, `al volver a la de Redactor, su respuesta lleva «${kept}»`);
        await execute(`const input = document.querySelector(arguments[0]); input.value = ''; input.dispatchEvent(new Event('input', { bubbles: true })); return true;`, [replyField(ASK)]);

        // Respuesta, con doble pulsación y la bandeja aún sin poner al día (otra lectura en curso):
        // se envía una vez y no se ofrece otra vez mientras tanto.
        await journey('holdAttention(true)');
        await journey('attentionChanged()');
        await waitUntil(async () => (await journey('attentionWaiting')) > 0 || null, driver, head);
        // Se cuentan las llamadas, no lo que acepta la galería (que descarta la segunda).
        const callsBeforeAnswer = await calls();
        await execute(`const b = [...document.querySelectorAll(arguments[0])].find((x) => x.textContent.trim() === '1 Sí');
          b.click(); b.click(); return true;`, [answerButton]);
        await waitUntil(async () => (await journey('answers')).length > 0 || null, driver, head);
        const stale = await soon(() => item(ASK), (v) => !v);
        expect(!stale, 'ya respondida, la pregunta se sigue ofreciendo mientras la bandeja se pone al día');
        if (stale?.buttons.some((b) => b.text === '1 Sí' && !b.disabled)) await click(answerButton, '1 Sí');
        // Con la lectura aún retenida, ir a otra pestaña y volver monta otra vez la bandeja: lo
        // respondido no puede volver a ofrecerse.
        await click('#right-panel [role="tab"]', 'El bot');
        await click('#right-panel [role="tab"]', 'Te necesita');
        await waitUntil(async () => (await item(OTHER)) || null, driver, attentionPanel);
        const remounted = await item(ASK);
        expect(!remounted, 'al volver a «Te necesita» con la bandeja sin poner al día, se ofrece otra vez la ya respondida');
        if (remounted?.buttons.some((b) => b.text === '1 Sí' && !b.disabled)) await click(answerButton, '1 Sí');
        assert.equal(await calls(), callsBeforeAnswer + 1, 'la respuesta sale más de una vez hacia omabotd');
        await journey('holdAttention(false)');
        const rest = await waitUntil(async () => {
          const value = await attentionPanel();
          return !value.text.includes('¿Incluyo la lista') && value.text.includes('1 cosa pendiente') ? value : null;
        }, driver, attentionPanel);
        assert.deepEqual(await journey('answers'), [{ id: ASK, answer: 'Sí' }], 'una sola respuesta enviada');
        expect(!(await execute(`return document.querySelector('#right-panel section.inbox [role="alert"]')?.textContent ?? ''`)),
          'tras responder queda un error a la vista');
        // La otra petición no se oculta ni se da por respondida.
        expect(rest.text.includes('«Coordi»: ¿Reservo la sala pequeña para el jueves?'), 'al contestar a Redactor desaparece la petición de Coordi');
        expect(!rest.text.includes('Nada pendiente'), 'con la petición de Coordi pendiente se dice «Nada pendiente»');

        // El encargo sigue: Redactor vuelve a trabajar y luego entrega.
        const resumed = await waitUntil(async () => {
          const value = await nowPanel();
          return value?.includes('Redactor trabaja en') ? value : null;
        }, driver, nowPanel);
        await shot('respondida');
        expect(!resumed.includes('espera tu respuesta'), 'ya respondida, «Ahora mismo» sigue esperando la respuesta');
        await finish();
        await waitUntil(async () => (await text()).includes('Redactor ha terminado') || null, driver, text);
        const delivered = await waitUntil(async () => {
          const value = await nowPanel();
          return value?.includes('Redactor entregó') ? value : null;
        }, driver, nowPanel);
        await shot('encargo-continua', 'now');
        assert.match(delivered, /Redactor entregó «Resumir la reunión de ayer»: el informe está por revisar\.\s*Ver el informe en Tareas/);
        expect((await attentionPanel()).text.includes('¿Reservo la sala pequeña'), 'al terminar el encargo desaparece la petición de Coordi');
      }

      /**
       * `primer-permiso`: Redactor pide permiso para escribir el resumen a mitad del encargo (llega
       * durante un corte) mientras Coordi pide otro sin relación. La persona ve quién lo pide, para
       * qué y qué hace cada opción, y prueba las tres hasta ver el resultado: «para esta sesión»
       * (tras un error y con doble pulsación), «Denegar» en otra de Redactor y «una vez» en la de
       * Coordi. Cada decisión solo alcanza su petición.
       */
      async function firstPermission() {
        const WRITE = 'permiso-escribir';
        const REMOVE = 'permiso-borrar';
        const WEB = 'permiso-web';
        const card = (id: string) => `#right-panel li[data-attention-key="question:${id}"]`;
        const outcome = (): Promise<string> => execute(`return document.querySelector('#right-panel section.inbox .outcome')?.textContent.replace(/\\s+/g, ' ').trim() ?? ''`);
        const answers = (): Promise<{ id: string; answer: string; grant?: boolean }[]> => journey('answers');
        const grantsOf = (): Promise<{ bot_id: string; approval: { action: string; scope: string } }[]> => journey('grants');
        /** Elige una petición pulsando su cabecera, antes llevada al centro (las pestañas fijas tapan). */
        const pick = async (id: string) => {
          await execute(`document.querySelector(arguments[0] + ' button.main')?.scrollIntoView({ block: 'center' }); return true;`, [card(id)]);
          await click(`${card(id)} button.main`, '');
          return waitUntil(async () => {
            const value = await item(id);
            return value?.selected ? value : null;
          }, driver, () => item(id));
        };

        await click('#right-panel-toggle', 'Panel del bot');
        await click('#right-panel [role="tab"]', 'Te necesita');
        await waitUntil(async () => (await nowPanel())?.includes('Redactor trabaja en') || null, driver, nowPanel);

        if (scenario === 'permisos-agrupados' || scenario === 'contador-reiniciado') {
          const batches = (): Promise<number> => journey('requests.filter(r => r === "answer_questions").length');
          const ready = (id: string, count: number) => waitUntil(async () => {
            const shown = await item(id);
            return shown?.buttons.some(b => b.text === 'Aprobar las ' + count && !b.disabled) ? shown : null;
          }, driver, attentionPanel);
          const pointer = (id: string, selector: string, phase: string, detail: number, x = 100, time = 0) => execute(`
            const button = document.querySelector(arguments[0] + ' .actions ' + arguments[1]);
            if (!button || button.disabled) throw new Error('Decisión no disponible');
            for (const type of arguments[2].split(' ')) {
              const event = new PointerEvent(type, {
                bubbles: true, cancelable: true, detail: arguments[3], clientX: arguments[4], clientY: 100,
              });
              // El tiempo entre clics no depende de la latencia de WebDriver.
              Object.defineProperty(event, 'timeStamp', { value: arguments[5] });
              button.dispatchEvent(event);
            }`, [card(id), selector, phase, detail, x, time]);
          for (const name of ['write', 'copy']) await journey(`requestPermission("${name}")`);
          await ready(WRITE, 2);
          const approveGroup = '[data-keyboard-decision="approve"]';
          await pointer(WRITE, approveGroup, 'pointerdown', 1);
          await journey('requestPermission("stale")');
          await ready(WRITE, 3);
          await pointer(WRITE, approveGroup, 'pointerup click', 1);
          await settle();
          assert.equal(await batches(), 0);
          assert.equal(await calls(), 0);
          assert.match(await alertText(), /Revisa el grupo/);
          for (const name of ['retry', 'last']) await journey(`requestPermission("${name}")`);
          const group = await ready(WRITE, 5);
          expect(group.fits && group.detail.includes('«Redactor» pide 5 veces permiso para escribir el fichero «notas/resumen-reunion.md»')
            && group.detail.includes('Solo respondes a la primera petición')
            && group.detail.includes('una vez por petición') && group.detail.includes('hasta que lo revoques'),
            'no se distinguen la primera, el grupo y la sesión');
          await shot('grupo');
          await journey('requestPermission("separate")');
          const other = await waitUntil(() => item('otra'), driver, attentionPanel);
          assert.ok(other.title.startsWith('«Coordi»:') && other.fits);
          await press('1');
          await ready('copia', 4);
          assert.deepEqual(await answers(), [{ id: WRITE, answer: 'Permitir' }]);
          await shot('solo-primera');
          await pause();
          await execute(`const b = document.querySelector(arguments[0] + ' [data-keyboard-decision="approve"]');
            b.click(); b.click(); return true;`, [card('copia')]);
          await ready('pendiente-1', 2);
          assert.equal(await batches(), 1);
          assert.match(await outcome(), /Permitido una vez a «Redactor»/);
          assert.match(await alertText(), /1 de 4 respuestas.*caducada/);
          await shot('parcial');
          await journey('connection("disconnected")');
          await waitUntil(async () => (await head()).includes('Sin conexión') || null, driver, head);
          for (const key of ['a', 'd', 's', '1']) await press(key);
          await journey('connection("connected")');
          await ready('pendiente-1', 2);
          for (const key of ['a', 'd', 's', '1']) await press(key, true);
          await settle();
          assert.equal(await batches(), 1);
          assert.equal(await calls(), 1);
          await pause();
          await press('d');
          await waitUntil(async () => (await outcome()).includes('Denegado a «Redactor»') || null, driver, outcome);
          assert.match(await outcome(), /2 peticiones iguales/);
          assert.equal(await batches(), 2);
          assert.deepEqual(await answers(), [
            { id: WRITE, answer: 'Permitir' }, { id: 'copia', answer: 'Permitir' },
            { id: 'pendiente-1', answer: 'Denegar' }, { id: 'pendiente-2', answer: 'Denegar' },
          ]);
          assert.deepEqual(await grantsOf(), []);
          assert.ok(await item('otra'));
          await shot('denegadas');

          // El acuse llega antes del segundo clic, que ya cae sobre otra tarjeta.
          for (const name of ['firstClick', 'session', 'remaining']) await journey(`requestPermission("${name}")`);
          await pick('primer-clic');
          await ready('primer-clic', 3);
          await pointer('primer-clic', 'button', 'pointerdown pointerup click', 1, 100, 1000);
          await ready('sesion', 2);
          if (scenario === 'contador-reiniciado') {
            await pointer('sesion', 'button', 'pointerdown pointerup click', 1, 103, 1100);
          } else {
            await pointer('sesion', 'button', 'pointerdown pointerup click', 2, 100, 1600);
          }
          await settle();
          assert.equal(await calls(), 2);
          assert.equal(await batches(), 2);
          assert.deepEqual((await answers()).slice(4), [{ id: 'primer-clic', answer: 'Permitir' }]);
          assert.deepEqual(await grantsOf(), []);

          await pause();
          await press('s');
          await waitUntil(async () => (await outcome()).includes('Permitido para esta sesión a «Redactor»') || null, driver, outcome);
          assert.deepEqual((await answers()).slice(5), [{ id: 'sesion', answer: 'Permitir', grant: true }]);
          assert.deepEqual((await grantsOf()).map(g => [g.bot_id, g.approval.action, g.approval.scope]),
            [['bot-redactor', 'tool:write', 'notas/resumen-reunion.md']]);
          assert.ok(await item('restante'));
          assert.ok(await item('otra'));
          await shot('sesion');
          return;
        }

        // Coordi pide algo sin relación y Redactor pide permiso durante un corte: al reconectar, la
        // lectura lo trae aunque su evento se perdiera.
        await journey('requestPermission("web")');
        await waitUntil(() => item(WEB), driver, attentionPanel);
        // Al reconectar, `list_questions` falla: la bandeja llega, pero sin el detalle de la petición.
        await journey('failQuestions(true)');
        await journey('requestPermission("write", true)');
        const asked = await waitUntil(() => item(WRITE), driver, attentionPanel);
        await waitUntil(async () => (await head()).startsWith('2 cosas pendientes') || null, driver, head);
        expect(asked.kind.startsWith('Aprobación') && asked.title === '«Redactor»: Escribe el fichero notas/resumen-reunion.md' && asked.fits,
          `el permiso se ve como «${asked.kind} · ${asked.title}»${asked.fits ? '' : ', cortado'}`);
        expect(!asked.selected && (await item(WEB))?.selected, 'la petición elegida al llegar no es la de Coordi, la primera');

        // Sin el detalle no se sabe qué se concedería: «para esta sesión» queda apagado (botón y `s`),
        // se dice por qué y se puede recargar.
        const bare = await pick(WRITE);
        expect(bare.detail.includes('Falta el detalle de esta petición') && !bare.detail.includes('Permitir para esta sesión:'),
          `sin detalle, la petición dice «${bare.detail}»`);
        assert.equal(bare.buttons.find((b) => b.text === 'Permitir para esta sesión')?.disabled, true, 'sin detalle se puede permitir para la sesión');
        const callsBare = await calls();
        await press('s');
        await settle();
        assert.equal(await calls(), callsBare, 'sin detalle, `s` concede para la sesión');
        expect((await alertText()).startsWith('Falta el detalle de esta petición'), `sin detalle, «s» no lo explica: «${await alertText()}»`);
        await shot('falta-detalle', 'focus');
        await journey('failQuestions(false)');
        await execute(`document.querySelector(arguments[0] + ' .missing-detail')?.scrollIntoView({ block: 'center' }); return true;`, [card(WRITE)]);
        await click(`${card(WRITE)} button`, 'Recargar el detalle');
        await waitUntil(async () => {
          const value = await item(WRITE);
          return value && !value.detail.includes('Falta el detalle') && value.buttons.some((b) => b.text === 'Permitir para esta sesión' && !b.disabled) ? value : null;
        }, driver, () => item(WRITE));
        await pick(WEB);
        // La de Coordi, en el panel y en su tarjeta del chat: en palabras («abrir páginas de…») con
        // el dominio exacto, sin el nombre de la herramienta, y «Permitir una vez» en los dos.
        const web = await item(WEB);
        expect(!!web?.detail.includes('Permitir para esta sesión: «Coordi» no volverá a pedirte permiso para abrir páginas de «calendario.example»')
          && !web.detail.includes('WebFetch') && web.buttons.some((b) => b.text === '1 Permitir una vez'),
        `en el panel, la petición de Coordi dice «${web?.detail}»`);
        const chatCard = (): Promise<{ text: string; buttons: string[] } | null> => execute(`
          const card = [...document.querySelectorAll('.main-content section.question')].find((s) => s.textContent.includes('calendario.example'));
          return card ? { text: card.textContent.replace(/\\s+/g, ' ').trim(),
            buttons: [...card.querySelectorAll('button.option')].map((b) => b.textContent.trim()) } : null;`);
        const inChat = await waitUntil(chatCard, driver, text);
        expect(inChat.text.includes('Permitir para esta sesión: abrir páginas de «calendario.example»')
          && !inChat.text.includes('tool:') && !inChat.text.includes('WebFetch'), `la tarjeta del chat dice «${inChat.text}»`);
        expect(inChat.buttons.includes('Permitir una vez') && inChat.buttons.includes('Denegar'), `la tarjeta del chat ofrece ${JSON.stringify(inChat.buttons)}`);
        if (width < 720) {
          // En estrecho el panel tapa el chat: se pliega para ver la tarjeta y se vuelve a abrir.
          await click('#right-panel button', 'Plegar panel derecho');
          await execute(`[...document.querySelectorAll('.main-content section.question')].find((s) => s.textContent.includes('calendario.example'))
            ?.scrollIntoView({ block: 'center' }); return true;`);
          await capture('tarjeta-chat');
          await click('#right-panel-toggle', 'Panel del bot');
          await click('#right-panel [role="tab"]', 'Te necesita');
          await waitUntil(() => item(WRITE), driver, attentionPanel);
        }
        const waiting = await soon(nowPanel, (v) => !!v?.includes('espera tu permiso'));
        expect(/^Redactor espera tu permiso para seguir con «Resumir la reunión de ayer»: lo tienes en «Te necesita»\.\s*Responder ahora/.test(waiting ?? ''),
          `«Ahora mismo» no dice que espera un permiso: «${(waiting ?? '').replace(/\s+/g, ' ')}»`);
        const label: string | null = await execute(`return [...document.querySelectorAll('#right-panel button')]
          .find((b) => b.textContent.trim() === 'Responder ahora')?.getAttribute('aria-label') ?? null`);
        expect(label === 'Responder ahora a Redactor: ir a su petición de permiso en «Te necesita»', `«Responder ahora» se anuncia como «${label}»`);
        await shot('pendiente');
        if (width < 720) await shot('pendiente-ahora-mismo', 'now');
        // «Ahora mismo» de General: los dos turnos terminados de Coordi en una sola línea.
        expect(!(waiting ?? '').includes('Empieza un turno') && (waiting ?? '').split('Terminó').length === 2,
          `«Ahora mismo» repite los turnos: «${(waiting ?? '').replace(/\s+/g, ' ')}»`);

        // «Responder ahora» elige la de Redactor sin decidir nada. Su tarjeta dice quién, para qué
        // y qué hace cada opción.
        await click('#right-panel button', 'Responder ahora');
        const chosen = await waitUntil(async () => {
          const value = await item(WRITE);
          return value?.selected && value.focused ? value : null;
        }, driver, () => item(WRITE));
        await shot('responder-ahora', 'focus');
        assert.deepEqual(await answers(), [], '«Responder ahora» no decide por la persona');
        expect(chosen.inView, 'tras «Responder ahora» la petición de Redactor no se ve');
        for (const [text, problem] of [
          ['«Redactor» pide permiso para seguir con «Resumir la reunión de ayer».', 'no dice qué bot pide permiso ni para qué'],
          ['Permitir una vez: «Redactor» lo hace solo esta vez; si vuelve a pedirlo, te preguntará otra vez.', 'no explica «Permitir una vez»'],
          ['Permitir para esta sesión: «Redactor» no volverá a pedirte permiso para escribir el fichero «notas/resumen-reunion.md» hasta que reinicies omaBOT. Puedes revocarlo en su panel, en «Permitido en esta sesión».', 'no explica «Permitir para esta sesión»'],
          ['Denegar: «Redactor» no lo hace y recibe tu negativa.', 'no explica «Denegar»'],
        ] as const) expect(chosen.detail.includes(text), `la petición de Redactor ${problem}: «${chosen.detail}»`);
        const labels = chosen.buttons.map((b) => b.text);
        expect(['1 Permitir una vez', '2 Denegar', 'Permitir para esta sesión'].every((t) => labels.includes(t)), `sus botones son ${JSON.stringify(labels)}`);
        await execute(`document.querySelector(arguments[0] + ' .actions')?.scrollIntoView({ block: 'end' }); return true;`, [card(WRITE)]);
        await capture('opciones');

        // Sin conexión: nada se envía, tampoco con los atajos, y se dice por qué.
        await journey('connection("disconnected")');
        await waitUntil(async () => (await head()).includes('Sin conexión') || null, driver, head);
        const callsOffline = await calls();
        for (const key of ['a', 's', 'd']) await press(key);
        await settle();
        assert.equal(await calls(), callsOffline, 'sin conexión, un atajo de teclado decide un permiso');
        expect((await alertText()).startsWith('Sin conexión con omabotd: no se ha enviado nada'), `sin conexión, el atajo no lo explica: «${await alertText()}»`);
        expect(!!(await item(WRITE))?.buttons.filter((b) => b.text !== 'Ver tarea').every((b) => b.disabled), 'sin conexión se puede pulsar una decisión');
        await shot('sin-conexion');
        await journey('connection("connected")');
        await waitUntil(async () => (await head()) === '2 cosas pendientes' || null, driver, head);
        // Al reconectar, la repetición de una tecla mantenida durante el corte no decide nada.
        for (const key of ['s', 'a', 'd', '1']) await press(key, true);
        await settle();
        assert.equal(await calls(), callsOffline, 'al reconectar, una tecla mantenida decide un permiso');

        // Error al permitir para la sesión: lo dice, sigue pendiente y no hay concesión.
        await journey('failAnswer(true)');
        await click(`${card(WRITE)} .actions button`, 'Permitir para esta sesión');
        const failed: string = await waitUntil(async () => (await alertText()).startsWith('No se pudo') ? alertText() : null, driver, alertText);
        await shot('error');
        expect(/Sigue pendiente/.test(failed), `el error al permitir dice «${failed}»`);
        expect(!!(await item(WRITE)), 'tras fallar, la petición de Redactor desaparece');
        expect(!(await outcome()), `tras fallar se da por decidida: «${await outcome()}»`);
        assert.deepEqual(await grantsOf(), [], 'una decisión fallida crea una concesión');
        await journey('failAnswer(false)');

        // Doble pulsación con la bandeja aún sin poner al día: una sola decisión, solo para Redactor.
        await journey('holdAttention(true)');
        await journey('attentionChanged()');
        await waitUntil(async () => (await journey('attentionWaiting')) > 0 || null, driver, head);
        const callsBefore = await calls();
        await execute(`const b = [...document.querySelectorAll(arguments[0] + ' .actions button')].find((x) => x.textContent.trim() === 'Permitir para esta sesión');
          b.click(); b.click(); return true;`, [card(WRITE)]);
        await waitUntil(async () => (await answers()).length > 0 || null, driver, head);
        const stale = await soon(() => item(WRITE), (v) => !v);
        expect(!stale, 'ya decidida, la petición se sigue ofreciendo mientras la bandeja se pone al día');
        await journey('holdAttention(false)');
        await waitUntil(async () => (await head()) === '1 cosa pendiente' || null, driver, head);
        assert.equal(await calls(), callsBefore + 1, 'la decisión sale más de una vez hacia omabotd');
        assert.deepEqual(await answers(), [{ id: WRITE, answer: 'Permitir', grant: true }], 'solo la petición de Redactor, para la sesión');
        assert.deepEqual((await grantsOf()).map((g) => [g.bot_id, g.approval.action, g.approval.scope]),
          [['bot-redactor', 'tool:write', 'notas/resumen-reunion.md']], 'la concesión no es solo la de Redactor');
        expect(!!(await item(WEB)), 'al permitir a Redactor desaparece la petición de Coordi');
        const session = await soon(outcome, (v) => !!v);
        // Lo concedido es la acción y el alcance confirmados; el resumen va aparte, como dato.
        expect(session === 'Permitido para esta sesión a «Redactor»: escribir el fichero «notas/resumen-reunion.md». «Redactor» no volverá a pedirte permiso para esto, en ningún encargo, hasta que lo revoques en su panel («Permitido en esta sesión») o se reinicie omabotd; cerrar la ventana no lo quita. La petición decía «Escribe el fichero notas/resumen-reunion.md».',
          `tras permitir para la sesión, el resultado dice «${session}»`);
        const resumed = await waitUntil(async () => {
          const value = await nowPanel();
          return value?.includes('Redactor trabaja en') ? value : null;
        }, driver, nowPanel);
        expect(!resumed.includes('espera tu permiso'), 'ya decidido, «Ahora mismo» sigue esperando el permiso');
        await shot('permitido-sesion');

        // Redactor pide otra (borrar, sin «para esta sesión») y queda detrás de la de Coordi.
        await journey('requestPermission("remove")');
        await waitUntil(() => item(REMOVE), driver, attentionPanel);

        // Permitir una vez la de Coordi con `a` mantenida: la primera pulsación decide la de Coordi y
        // las repeticiones no alcanzan la de Redactor, que pasa a estar elegida.
        await pick(WEB);
        await press('a');
        await waitUntil(async () => (await answers()).length === 2 || null, driver, head);
        await waitUntil(async () => !(await item(WEB)) || null, driver, attentionPanel);
        for (let n = 0; n < 3; n++) await press('a', true);
        await settle();
        assert.deepEqual(await answers(), [{ id: WRITE, answer: 'Permitir', grant: true }, { id: WEB, answer: 'Permitir' }],
          'una tecla mantenida decide también la petición siguiente');
        assert.equal((await grantsOf()).length, 1, '«Permitir una vez» crea una concesión');
        expect(!!(await item(REMOVE)), 'la tecla mantenida se llevó la petición de Redactor');
        const once = await soon(outcome, (v) => v.startsWith('Permitido una vez'));
        expect(once === 'Permitido una vez a «Coordi»: «Abre calendario.example». Si vuelve a pedirlo, te preguntará otra vez.',
          `tras permitir una vez, el resultado dice «${once}»`);
        await waitUntil(async () => (await head()) === '1 cosa pendiente' || null, driver, head);
        await shot('permitido-una-vez');

        // Denegar la de Redactor desde «Responder ahora».
        // Solo «espera tu»: el texto exacto ya se comprueba arriba y aquí no debe cortar el recorrido.
        await waitUntil(async () => (await nowPanel())?.includes('espera tu') || null, driver, nowPanel);
        await click('#right-panel button', 'Responder ahora');
        const removal = await waitUntil(async () => {
          const value = await item(REMOVE);
          return value?.selected ? value : null;
        }, driver, () => item(REMOVE));
        expect(!removal.buttons.some((b) => b.text === 'Permitir para esta sesión'), 'ofrece «para esta sesión» donde no se admite');
        expect(removal.detail.includes('«Para esta sesión» no está disponible para esta petición: omaBOT preguntará cada vez.'),
          `no explica por qué falta «para esta sesión»: «${removal.detail}»`);
        await click(`${card(REMOVE)} .actions button`, '2 Denegar');
        await waitUntil(async () => (await answers()).length === 3 || null, driver, head);
        assert.deepEqual((await answers())[2], { id: REMOVE, answer: 'Denegar' }, 'la negativa no va a su petición');
        assert.equal((await grantsOf()).length, 1, 'denegar crea una concesión');
        const denied = await soon(outcome, (v) => v.startsWith('Denegado'));
        expect(denied === 'Denegado a «Redactor»: «Borra el fichero notas/borrador.md». No lo hará y ya tiene tu respuesta.',
          `tras denegar, el resultado dice «${denied}»`);
        await waitUntil(async () => (await head()) === 'Nada pendiente.' || null, driver, head);
        await shot('denegado');

        // «Recargar el detalle» con una lectura que llega vieja: mientras espera, la persona contesta
        // una petición (A) y llega otra (B). Al llegar, solo completa la suya (X): A no vuelve y B
        // conserva su detalle, en el panel y en el chat.
        const SEARCH = 'permiso-buscar';
        const ACTA = 'permiso-acta';
        const AGENDA = 'permiso-agenda';
        const inChatWith = (needle: string): Promise<string | null> => execute(`
          const card = [...document.querySelectorAll('.main-content section.question')].find((s) => s.textContent.includes(arguments[0]));
          return card ? card.textContent.replace(/\\s+/g, ' ').trim() : null;`, [needle]);
        await journey('requestPermission("search")');
        await waitUntil(() => item(SEARCH), driver, attentionPanel);
        await journey('failQuestions(true)');
        await journey('requestPermission("acta", true)');
        await waitUntil(() => item(ACTA), driver, attentionPanel);
        await journey('failQuestions(false)');
        expect((await pick(ACTA)).detail.includes('Falta el detalle'), 'tras fallar la lectura, la petición tiene el detalle');
        await journey('holdQuestions(true)');
        await execute(`document.querySelector(arguments[0] + ' .missing-detail')?.scrollIntoView({ block: 'center' }); return true;`, [card(ACTA)]);
        await click(`${card(ACTA)} button`, 'Recargar el detalle');
        await waitUntil(async () => (await journey('questionsWaiting')) > 0 || null, driver, head);
        await pick(SEARCH);
        await click(`${card(SEARCH)} .actions button`, '2 Denegar');
        await waitUntil(async () => !(await item(SEARCH)) && !(await inChatWith('salas libres')) || null, driver, attentionPanel);
        await journey('requestPermission("agenda")');
        await waitUntil(async () => (await inChatWith('agenda.example')) || null, driver, text);
        await journey('holdQuestions(false)');
        const reloaded = await waitUntil(async () => {
          const value = await item(ACTA);
          return value && !value.detail.includes('Falta el detalle') ? value : null;
        }, driver, () => item(ACTA));
        await settle();
        expect(!(await item(SEARCH)) && !(await inChatWith('salas libres')), 'la lectura vieja devuelve la petición ya contestada');
        // El Hub guarda el alcance en minúsculas: se dice lo concedido y la petición tal como vino.
        expect(reloaded.detail.includes('escribir el fichero «notas/acta.md» (la petición decía «notas/Acta.MD»; la sesión no distingue mayúsculas)'),
          `la petición recargada dice «${reloaded.detail}»`);
        await shot('detalle-recargado');
        await waitUntil(() => item(AGENDA), driver, attentionPanel);
        const agenda = await pick(AGENDA);
        expect(!agenda.detail.includes('Falta el detalle') && agenda.buttons.some((b) => b.text === 'Permitir para esta sesión' && !b.disabled),
          `la lectura vieja quita el detalle de la petición que llegó después: «${agenda.detail}»`);
        const agendaChat = await inChatWith('agenda.example');
        expect(!!agendaChat?.includes('Permitir para esta sesión: abrir páginas de «agenda.example»'),
          `la lectura vieja quita del chat la petición que llegó después: «${agendaChat}»`);
        for (const id of [ACTA, AGENDA]) {
          await pick(id);
          await click(`${card(id)} .actions button`, '2 Denegar');
          await waitUntil(async () => !(await item(id)) || null, driver, attentionPanel);
        }
        assert.deepEqual((await answers()).slice(3).map((a) => [a.id, a.answer, !!a.grant]),
          [[SEARCH, 'Denegar', false], [ACTA, 'Denegar', false], [AGENDA, 'Denegar', false]], 'cada negativa no va a su petición');
        await waitUntil(async () => (await head()) === 'Nada pendiente.' || null, driver, head);

        // La recarga general al reconectar lee las preguntas y tarda en el resto del lote: mientras,
        // se contesta una (A) y llega otra (B). Al terminar, A no vuelve y B sigue, en los dos sitios.
        const HORA = 'permiso-hora';
        const TIEMPO = 'permiso-tiempo';
        await journey('requestPermission("hora")');
        await waitUntil(async () => (await item(HORA)) && (await inChatWith('hora.example')) || null, driver, attentionPanel);
        await journey('holdBriefs(true)');
        await journey('connection("disconnected")');
        await waitUntil(async () => (await head()).includes('Sin conexión') || null, driver, head);
        await journey('connection("connected")');
        await waitUntil(async () => (await journey('briefsWaiting')) > 0 || null, driver, head);
        await waitUntil(async () => (await item(HORA)) && !(await head()).includes('Sin conexión') || null, driver, head);
        await pick(HORA);
        await click(`${card(HORA)} .actions button`, '2 Denegar');
        await waitUntil(async () => !(await item(HORA)) && !(await inChatWith('hora.example')) || null, driver, attentionPanel);
        await journey('requestPermission("tiempo")');
        await waitUntil(async () => (await inChatWith('tiempo.example')) || null, driver, text);
        await journey('holdBriefs(false)');
        await waitUntil(async () => (await journey('briefsWaiting')) === 0 || null, driver, head);
        await settle();
        expect(!(await inChatWith('hora.example')) && !(await item(HORA)), 'la recarga al reconectar devuelve la petición ya contestada');
        const tiempoChat = await inChatWith('tiempo.example');
        expect(!!tiempoChat?.includes('Permitir para esta sesión: abrir páginas de «tiempo.example»'),
          `la recarga al reconectar quita del chat la petición que llegó después: «${tiempoChat}»`);
        await waitUntil(() => item(TIEMPO), driver, attentionPanel);
        const tiempo = await pick(TIEMPO);
        expect(!tiempo.detail.includes('Falta el detalle') && tiempo.buttons.some((b) => b.text === 'Permitir para esta sesión' && !b.disabled),
          `la recarga al reconectar quita el detalle de la petición que llegó después: «${tiempo.detail}»`);
        await click(`${card(TIEMPO)} .actions button`, '2 Denegar');
        await waitUntil(async () => !(await item(TIEMPO)) || null, driver, attentionPanel);
        assert.deepEqual((await answers()).slice(6).map((a) => [a.id, a.answer, !!a.grant]),
          [[HORA, 'Denegar', false], [TIEMPO, 'Denegar', false]], 'cada negativa no va a su petición');
        await waitUntil(async () => (await head()) === 'Nada pendiente.' || null, driver, head);

        // El encargo sigue hasta el informe.
        await finish();
        await waitUntil(async () => (await nowPanel())?.includes('Redactor entregó') || null, driver, nowPanel);
        await shot('encargo-continua', 'now');
      }

      /**
       * `primer-fallo`: Redactor no puede con el primer encargo (sin repositorio, así que no hay PR
       * que «Retomar») y la tarea pasa a fallida durante un corte. Al reconectar, «Te necesita» dice
       * quién falló, por qué, qué queda pendiente y cómo seguir; la salida (pedírselo a Coordi) solo
       * prepara un mensaje: ni con doble pulsación ni al reconectar envía, reintenta ni autoriza nada.
       */
      async function firstFailure() {
        // Clave vigente: `task_failed:<tarea>:<intento>:<despacho>` (la del último intento).
        const KEY = 'task_failed:tarea-resumen:1:1';
        const card = `#right-panel li[data-attention-key="${KEY}"]`;
        const failedCard = (): Promise<Shown | null> => execute(`
          const li = document.querySelector(arguments[0]);
          if (!li) return null;
          const title = li.querySelector('.title');
          const r = title.getBoundingClientRect();
          return { kind: li.querySelector('.kind')?.textContent.trim() ?? '', title: title.textContent.trim(),
            selected: li.getAttribute('aria-current') === 'true', focused: document.activeElement === li.querySelector('button.main'),
            inView: true, fits: title.scrollWidth <= title.clientWidth + 1 && r.left >= 0 && r.right <= innerWidth + 1,
            detail: (li.querySelector('.detail')?.innerText ?? '').replace(/\\s+/g, ' ').trim(),
            buttons: [...li.querySelectorAll('.actions button')].map((b) => ({ text: b.textContent.replace(/\\s+/g, ' ').trim(), disabled: b.disabled })) };`, [card]);
        const outcome = (): Promise<string> => execute(`return document.querySelector('#right-panel section.inbox .outcome')?.textContent.replace(/\\s+/g, ' ').trim() ?? ''`);
        const composer = (): Promise<string | null> => execute(`return document.querySelector('#msg')?.value ?? null`);
        const sentCount = async () => ((await journey('sent')) as unknown[]).length;
        /** Lo que no debe salir hacia omabotd al pedir ayuda: ni reintentos, ni respuestas, ni cambios de la tarea. */
        const acting = async () => ((await journey('requests')) as string[])
          .filter((r) => /^(resume_task|retry_turn|update_task|move_task|create_task|answer_question|bot_send)$/.test(r)).length;
        const REASON = 'Su informe del intento 1: «No encuentro las notas de la reunión de ayer: la carpeta «notas» está vacía. Sin ellas no puedo resumirla.»';
        const PROMPT = 'Vuelve a intentar la tarea «Resumir la reunión de ayer» (tarea-resumen), la misma, sin crear otra.';

        await click('#right-panel-toggle', 'Panel del bot');
        await click('#right-panel [role="tab"]', 'Te necesita');
        await waitUntil(async () => (await nowPanel())?.includes('Redactor trabaja en') || null, driver, nowPanel);

        // Falla durante un corte: ningún evento llega; al reconectar, la lectura lo trae.
        const sentBefore = await sentCount();
        const actingBefore = await acting();
        await command('POST', '/execute/async', {
          script: 'const done = arguments[arguments.length - 1]; window.__journey.fail(true).then(() => done(true), (e) => done(String(e)));', args: [],
        });
        const shown = await waitUntil(failedCard, driver, attentionPanel);
        await waitUntil(async () => (await head()).startsWith('1 cosa pendiente') || null, driver, head);
        // Quién falló y en qué, sin repetir «Tarea fallida» en el título.
        expect(shown.kind === 'Tarea fallida' && shown.title === '«Redactor»: Resumir la reunión de ayer' && shown.fits,
          `la tarea fallida se ve como «${shown.kind} · ${shown.title}»${shown.fits ? '' : ', cortada'}`);
        expect(shown.selected, 'la tarea fallida, sola en la bandeja, no está elegida');
        // Por qué, qué queda y cómo seguir: el motivo llega con la lectura tras reconectar.
        const told = await soon(failedCard, (v) => !!v?.detail.includes('Su informe'));
        for (const [text, problem] of [
          ['Redactor no pudo terminar «Resumir la reunión de ayer».', 'no dice quién falló ni en qué'],
          [REASON, 'no da el motivo que informó Redactor'],
          ['La tarea está parada y no se reintenta sola.', 'no dice qué queda pendiente'],
          ['Para seguir, pídele a Coordi que la reintente (la misma tarea, sin crear otra) o que se la encargue a otro bot.', 'no dice cómo seguir'],
          ['«Pedírselo a Coordi» deja el mensaje preparado en su chat; no se envía hasta que lo mandes.', 'no dice qué hace «Pedírselo a Coordi»'],
        ] as const) expect(!!told?.detail.includes(text), `la tarea fallida ${problem}: «${told?.detail}»`);
        const labels = (told?.buttons ?? []).map((b) => b.text);
        expect(labels.includes('Pedírselo a Coordi') && labels.includes('Ver tarea'), `sus botones son ${JSON.stringify(labels)}`);
        const now = await soon(nowPanel, (v) => !v?.includes('trabaja en'));
        expect(!now?.includes('Redactor trabaja en'), `tras fallar, «Ahora mismo» sigue diciendo que trabaja: «${(now ?? '').replace(/\s+/g, ' ')}»`);
        const foot = await soon(counters, (v) => !v.footer?.includes('trabajando'));
        expect(!foot.footer?.includes('trabajando'), `tras fallar, el pie dice «${foot.footer}»`);
        await shot('fallo');
        if (width < 720) await shot('fallo-ahora-mismo', 'now');

        // Una respuesta sin texto a medias en el chat de Coordi: preparar el mensaje no la quita ni
        // escribe nada; lo dice y deja elegir.
        const ask = (times: number) => execute(`const b = [...document.querySelectorAll(arguments[0] + ' .actions button')].find((x) => x.textContent.trim() === 'Pedírselo a Coordi');
          if (b) for (let n = 0; n < arguments[1]; n++) b.click(); return !!b;`, [card, times]);
        const replying = (): Promise<boolean> => execute(`return !!document.querySelector('.replying')`);
        await execute(`const b = [...document.querySelectorAll('.main-content button.act')].find((x) => x.title === 'Responder a este mensaje');
          b?.click(); return !!b;`);
        await waitUntil(replying, driver, text);
        await ask(1);
        await settle();
        const kept = await soon(outcome, (v) => !!v);
        expect(kept.startsWith('En el chat de Coordi ya tienes algo a medias (texto, una respuesta o adjuntos): no lo he tocado.'),
          `con una respuesta sin texto a medias, el panel dice «${kept}»`);
        expect(await replying() && !(await composer())?.trim(), 'preparar el mensaje quita la respuesta a medias o escribe en ella');
        assert.equal(await sentCount(), sentBefore, 'con una respuesta a medias se envía algo');
        await execute(`document.querySelector('.replying button.x')?.click(); return true;`);
        await waitUntil(async () => !(await replying()) || null, driver, text);

        // Doble pulsación: un solo mensaje preparado, sin enviar ni tocar la tarea.
        await execute(`document.querySelector(arguments[0] + ' .actions')?.scrollIntoView({ block: 'end' }); return true;`, [card]);
        await ask(2);
        await settle();
        const prepared = await soon(composer, (v) => !!v?.trim());
        expect(prepared?.trim() === PROMPT, `el mensaje preparado para Coordi es «${prepared}»`);
        const said = await soon(outcome, (v) => !!v);
        expect(said === 'Mensaje preparado en el chat de Coordi: revísalo y envíalo cuando quieras. No se ha enviado nada.',
          `tras «Pedírselo a Coordi», el panel dice «${said}»`);
        assert.equal(await sentCount(), sentBefore, '«Pedírselo a Coordi» envía un mensaje');
        assert.equal(await acting(), actingBefore, '«Pedírselo a Coordi» reintenta, responde o cambia algo en omabotd');
        expect(!!(await failedCard()), 'al pedir ayuda, la tarea fallida desaparece de «Te necesita» sin que nadie la haya reintentado');
        await shot('mensaje-preparado');
        if (width < 720) {
          // En estrecho el panel tapa el chat: se pliega para ver el mensaje y se vuelve a abrir.
          await click('#right-panel button', 'Plegar panel derecho');
          await capture('mensaje-preparado-chat');
          await click('#right-panel-toggle', 'Panel del bot');
          await click('#right-panel [role="tab"]', 'Te necesita');
        }

        // Otro corte: al reconectar sigue la misma tarea fallida, con su motivo, y el mensaje sin enviar.
        await journey('connection("disconnected")');
        await waitUntil(async () => (await head()).includes('Sin conexión') || null, driver, head);
        await journey('connection("connected")');
        await waitUntil(async () => (await head()).startsWith('1 cosa pendiente') || null, driver, head);
        const again = await soon(failedCard, (v) => !!v?.detail.includes(REASON));
        expect(!!again?.detail.includes(REASON), `al reconectar, la tarea fallida dice «${again?.detail}»`);
        expect((await composer())?.trim() === PROMPT, `al reconectar, el mensaje preparado es «${await composer()}»`);
        assert.equal(await sentCount(), sentBefore, 'al reconectar se envía el mensaje preparado');
        assert.equal(await acting(), actingBefore, 'al reconectar se reintenta, responde o cambia algo en omabotd');
        await shot('fallo-reconectado');

        // Durante otro corte, Coordi se reasigna la tarea y su intento 2 también falla. Al reconectar,
        // mientras la lectura de intentos tarda y cuando falla, el informe de Redactor no se presenta
        // como el de Coordi; al leerse bien, sale el del intento 2.
        await journey('holdDispatches(true)');
        await journey('failDispatches(true)');
        await command('POST', '/execute/async', {
          script: 'const done = arguments[arguments.length - 1]; window.__journey.reassignFail().then(() => done(true), (e) => done(String(e)));', args: [],
        });
        const moved = await waitUntil(async () => {
          const value = await failedCard();
          return value?.title === '«Coordi»: Resumir la reunión de ayer' ? value : null;
        }, driver, failedCard);
        await waitUntil(async () => (await journey('dispatchesWaiting')) > 0 || null, driver, head);
        const waitingRead = (await failedCard())?.detail ?? moved.detail;
        expect(waitingRead.includes('Leyendo su informe…') && !waitingRead.includes('No encuentro las notas'),
          `reasignada y leyendo, la tarea fallida dice «${waitingRead}»`);
        await journey('holdDispatches(false)');
        const broken = await soon(failedCard, (v) => !!v?.detail.includes('No se pudo leer su informe'));
        expect(!!broken?.detail.includes('No se pudo leer su informe: puedes verlo en «Ver tarea».') && !broken.detail.includes('No encuentro las notas'),
          `reasignada y con la lectura fallida, la tarea fallida dice «${broken?.detail}»`);
        await shot('reasignada-sin-informe');
        await journey('failDispatches(false)');
        await journey('connection("disconnected")');
        await waitUntil(async () => (await head()).includes('Sin conexión') || null, driver, head);
        await journey('connection("connected")');
        const fresh = await soon(failedCard, (v) => !!v?.detail.includes('intento 2'));
        expect(!!fresh?.detail.includes('Coordi no pudo terminar «Resumir la reunión de ayer».')
          && fresh.detail.includes('Su informe del intento 2: «Tampoco tengo acceso a las notas de ayer.»')
          && !fresh.detail.includes('No encuentro las notas'), `reasignada y leída, la tarea fallida dice «${fresh?.detail}»`);
        assert.equal(await sentCount(), sentBefore, 'la reasignación envía un mensaje');
        assert.equal(await acting(), actingBefore, 'la reasignación reintenta, responde o cambia algo desde la app');
        await shot('reasignada-leida');
      }

      const start = continuous ? 'guide' : firstAddition ? 'alta' : scenario === 'recorrido' ? 'team'
        : scenario === 'sin-motores' ? 'guide&motores=ninguno'
        : scenario === 'sesion-recuperada' ? 'guide&motores=sesion'
        : scenario === 'ollama-sin-modelo' ? 'guide&motores=ollama'
        : scenario.startsWith('clave-') ? 'guide&motores=clave'
        : scenario.startsWith('turno-fallo') ? 'guide'
        : scenario === 'alta-corte' ? 'alta&reabrir=1'
        : scenario.startsWith('alta-ajustes') ? 'chat&alta=ajustes' : 'chat';
      await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/journey-gallery.html?start=${start}` });
      if (scenario === 'recorrido') {
        // «01:00» y «01:06» solo se muestran sin fecha si el encargo es de hoy.
        // Ambas formas de leer el reloj deben coincidir y respetar las fechas explícitas.
        assert.deepEqual(await execute(`
          const day = d => [d.getFullYear(), d.getMonth() + 1, d.getDate()];
          return [day(new Date()), day(new Date(Date.now())), new Date(0).getTime()];
        `), [[2026, 2, 18], [2026, 2, 18], 0]);
      }
      if (keyboard) {
        // Acciones de WebDriver sobre el foco del navegador. La región viva se comprueba
        // en el DOM de la galería simulada. La locución de Orca requiere una prueba manual.
        const keys = async (value: string) => {
          await command('POST', '/actions', { actions: [{
            type: 'key', id: 'keyboard', actions: [...value].flatMap(value => [
              { type: 'keyDown', value }, { type: 'keyUp', value },
            ]),
          }] });
          await settle();
        };
        const focused = (selector: string) => execute('return document.activeElement.matches(arguments[0])', [selector]);
        // El límite solo evita bucles. Entre hitos caben otros controles, pero si
        // aparece uno posterior antes del esperado, otra vuelta de Tab no lo arregla.
        const tabTo = async (selector: string, ...later: string[]) => {
          for (let i = 0; i < 80; i++) {
            await keys('\uE004');
            const hit = await execute(`
              return arguments[0].find(s => document.activeElement.matches(s)) ?? null;
            `, [[selector, ...later]]);
            if (hit === null) continue;
            assert.equal(hit, selector, `Tab llegó a ${hit} antes de ${selector}`);
            return;
          }
          assert.fail(`Tab no alcanza ${selector}`);
        };
        const enter = '\uE007';
        // Códigos de tecla de WebDriver (zona de uso privado de Unicode).
        const [TAB, SHIFT, RIGHT] = [0xE004, 0xE008, 0xE014].map((code) => String.fromCharCode(code));
        const shiftTab = async () => {
          await command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [
            { type: 'keyDown', value: SHIFT }, { type: 'keyDown', value: TAB },
            { type: 'keyUp', value: TAB }, { type: 'keyUp', value: SHIFT },
          ] }] });
          await settle();
        };
        type Focus = { at: string; text: string; ring: boolean; inView: boolean; result: string | null };
        /** Dónde está el foco: qué elemento, si se ve su indicador y si cabe en la ventana. */
        const where = (): Promise<Focus> => execute(`
          const el = document.activeElement;
          const r = el.getBoundingClientRect();
          const s = getComputedStyle(el);
          const result = el.closest('.tasks aside .result');
          return {
            at: el === document.body ? 'body' : el.tagName.toLowerCase() + (el.id ? '#' + el.id : '') + (el.className ? '.' + String(el.className).split(' ')[0] : ''),
            text: (el.getAttribute('aria-label') ?? el.innerText ?? '').replace(/\\s+/g, ' ').trim().slice(0, 80),
            ring: el !== document.body && el.matches(':focus-visible') && s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) > 0,
            inView: el !== document.body && r.width > 0 && r.height > 0 && r.top >= 0 && r.bottom <= innerHeight + 1 && r.left >= 0 && r.right <= innerWidth + 1,
            result: result ? result.innerText.replace(/\\s+/g, ' ').trim().slice(0, 400) : null,
          };`);
        const axeSource = new URL('../node_modules/axe-core/axe.min.js', import.meta.url);
        const accessible = async (selector: string, step: string) => {
          if (!await execute('return !!window.axe')) await execute(`${await readFile(axeSource, 'utf8')}\n return true;`);
          assert.deepEqual(await command('POST', '/execute/async', {
            script: `const [selector, done] = arguments;
              window.axe.run(document.querySelector(selector)).then(
                (r) => done(r.violations.map((v) => v.id + ': ' + v.nodes.map((n) => n.target).join(', '))), (e) => done([String(e)]));`,
            args: [selector],
          }), [], `${step}: axe`);
        };
        if (scenario.startsWith('alta-ajustes') || scenario === 'retirada-ajustes') {
          const [NAME, WORKDIR, REJECTED] = ['Brújula', '~/notas', 'motor desconocido: claude'];
          const [SPACE, DOWN] = [' ', String.fromCharCode(0xE015)];
          const NAME_FIELD = 'form.page input[maxlength="40"]';
          const SUBMIT = 'form.page .actions button[type="submit"]';
          /** Tab (o Mayús+Tab) hasta el control que cumple `probe` (sobre `el`, el enfocado). */
          const tabUntil = async (probe: string, label: string, back = false) => {
            for (let i = 0; i < 80; i++) {
              if (back) await shiftTab();
              else await keys(TAB);
              if (await execute(`const el = document.activeElement; return !!(${probe});`)) return;
            }
            assert.fail(`${back ? 'Mayús+Tab' : 'Tab'} no alcanza ${label}`);
          };
          const labelled = (label: string) => `el.textContent.replace(/\\s+/g, ' ').trim() === '${label}'`;
          const toggle = (label: string) => `el.matches('.toggle input') && el.closest('label').querySelector('.pname').textContent === '${label}'`;
          /** El foco está en `selector` y se ve: dentro de la ventana y sin nada que lo tape. */
          const focusOn = async (selector: string, step: string) => {
            await settle();
            const at = await where();
            const hit = await execute(`const el = document.activeElement, r = el.getBoundingClientRect();
              const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
              return el.matches(arguments[0]) && !!top && (el.contains(top) || top.contains(el))`, [selector]);
            expect(hit && at.inView, `${step}: el foco queda en ${at.at} («${at.text}», a la vista: ${at.inView})`);
            // Solo se desplaza el panel: si lo hace la ventana, las barras se van y queda un hueco.
            const shifted = await execute(`return [document.documentElement, document.body, ...document.querySelectorAll('.app, .main-content, .settings')]
              .filter((el) => el.scrollTop > 0).map((el) => el.tagName.toLowerCase() + '.' + el.className + ' ' + el.scrollTop)`);
            expect(shifted.length === 0, `${step}: se desplaza la ventana entera: ${shifted.join(' · ')}`);
          };
          /** Sin desplazamiento lateral: quién se sale de la ventana o de su columna. */
          const fits = async (step: string) => {
            const out = await execute(`
              const main = document.querySelector('.main-content');
              const boxes = [document.documentElement, main, ...main.querySelectorAll('.settings, .settings .layout, .content, .page, .form, .card')]
                .filter((el) => el.scrollWidth > el.clientWidth + 1);
              const parts = [...main.querySelectorAll('p, button, h1, h2, small, input:not([type="checkbox"], [type="radio"]), select, .tl, .pname')]
                .filter((el) => el.checkVisibility() && !el.closest('.sr-only')
                  && (el.getBoundingClientRect().right > innerWidth + 1 || (!el.matches('input, select, .row') && el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0)));
              return [...boxes, ...parts].map((el) => el.tagName.toLowerCase() + '.' + el.className + ' «' + (el.textContent ?? '').trim().slice(0, 30) + '»');`);
            expect(out.length === 0, `${step}: no cabe a lo ancho: ${out.join(' · ')}`);
          };
          const audit = (selector: string, step: string) => accessible(selector, step).catch((error) => expect(false, String(error)));
          /** El aviso de error, si se ve entero en la ventana. */
          const alert = (): Promise<{ text: string; inView: boolean }[]> => execute(`
            return [...document.querySelectorAll('.main-content [role="alert"]')].map((el) => { const r = el.getBoundingClientRect();
              return { text: el.textContent.trim(), inView: r.height > 0 && r.top >= 0 && r.bottom <= innerHeight + 1 }; });`);
          const alerts = async (message: string, step: string) => {
            const seen = await waitUntil(async () => {
              const value = await alert();
              return value.length ? value : null;
            }, driver, text);
            await settle();
            const now = await alert();
            assert.deepEqual(seen.map((a) => a.text), [message], step);
            expect(now[0]?.inView, `${step}: el aviso «${message}» queda fuera de la ventana`);
          };
          /** Lo rellenado en el formulario, tal como se ve. */
          const form = () => execute(`
            const caps = [...document.querySelectorAll('.caps .toggle')].filter((l) => l.querySelector('input').checked)
              .map((l) => l.querySelector('.pname').textContent);
            return { name: document.querySelector(arguments[0])?.value, engine: document.querySelector('form.page select')?.value,
              workdir: document.querySelector('form.page input[placeholder^="~/"]')?.value, caps,
              template: document.querySelector('form.page .lede')?.textContent.includes('Plantilla «Investigador»') };`, [NAME_FIELD]);

          if (scenario === 'retirada-ajustes') {
            const REMOVE = 'form.page .actions button.danger';
            const CUT = 'Se cortó la conexión antes de confirmar la retirada de «Redactor». Al reconectar, esta ficha se cerrará si ya se retiró; si sigue abierta, vuelve a intentarlo.';
            const BUSY = 'hay un turno en marcha';
            const label = (): Promise<string> => execute('return document.querySelector(arguments[0])?.textContent.trim() ?? ""', [REMOVE]);
            const team = () => journey('team.map(({ name }) => name)');
            const removals = async () => (await journey('removals')).length;
            const notices = (): Promise<string[]> => execute(`return [...document.querySelectorAll('.save-notice [role="alert"]')].map((el) => el.textContent.trim())`);
            /** Ctrl+, abre Ajustes desde cualquier sitio: la ficha se cierra. */
            const toSettings = async () => {
              const CTRL = String.fromCharCode(0xE009);
              await command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [
                { type: 'keyDown', value: CTRL }, { type: 'keyDown', value: ',' },
                { type: 'keyUp', value: ',' }, { type: 'keyUp', value: CTRL },
              ] }] });
              await waitUntil(() => execute('return !!document.querySelector("#settings-title") && !document.querySelector("form.page")'), driver, text);
            };
            /** De Ajustes a la ficha de Redactor, con el foco en «Retirar del equipo». */
            const openEditor = async () => {
              await toSettings();
              await tabUntil(labelled('Bots y permisos'), '«Bots y permisos»');
              await keys(enter);
              await tabUntil(`el.matches('.row[data-target="agent"]') && el.querySelector('strong').textContent === 'Redactor'`, 'Redactor en la lista');
              await keys(enter);
              await waitUntil(() => execute('return !!document.querySelector(arguments[0])', [REMOVE]), driver, text);
              await tabUntil(`el.matches('${NAME_FIELD}')`, 'el nombre');
              await tabUntil(`el.matches('input[placeholder^="~/"]')`, 'el directorio de trabajo');
              await tabUntil(`el.matches('${REMOVE}')`, '«Retirar del equipo»');
              assert.equal(await label(), 'Retirar del equipo');
            };
            const reload = async () => {
              await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/journey-gallery.html?start=${start}` });
              await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
            };
            const arm = async (step: string) => {
              await keys(enter);
              assert.equal(await label(), '¿Seguro? Pulsa otra vez', step);
            };
            /** Retirado: el chat abierto, el foco en su campo, sin avisos y sin Redactor. */
            const retired = async (step: string) => {
              await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
              await soon(where, (v) => v.at.includes('#msg'));
              await focusOn('#msg', step);
              assert.deepEqual(await alert(), [], `${step}: queda un error a la vista`);
              assert.deepEqual(await notices(), [], `${step}: queda un aviso`);
              assert.deepEqual(await journey('saved'), ['Coordi'], `${step}: agentes en el daemon`);
              assert.deepEqual(await team(), ['Coordi'], `${step}: agentes en la app`);
              await fits(step);
            };

            assert.equal(await execute('return innerWidth'), width);
            await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);

            // 1. Rechazo, con Intro de más mientras se retira. El temporizador de la primera
            // confirmación (4 s) no desarma la del reintento.
            await openEditor();
            await journey(`failRemove(${JSON.stringify(BUSY)})`);
            await journey('holdRemove(true)');
            const armedAt = Date.now();
            await arm('la primera pulsación no arma la confirmación');
            await capture('confirmar');
            await new Promise((resolve) => setTimeout(resolve, Math.max(0, 2_000 - (Date.now() - armedAt))));
            await keys(enter);
            await waitUntil(async () => await removals() > 0 || null, driver, text);
            assert.equal(await label(), 'Retirando…');
            await keys(enter + enter);
            await focusOn(REMOVE, 'mientras se retira');
            await journey('holdRemove(false)');
            await alerts(`No se pudo retirar a «Redactor». Vuelve a intentarlo. Motivo: ${BUSY}`, 'rechazo');
            assert.equal(await removals(), 1, 'Intro repetido pide otra retirada');
            assert.equal(await label(), 'Retirar del equipo', 'tras el rechazo sigue armada');
            const rearmedAt = Date.now();
            await arm('tras el rechazo no se puede volver a confirmar');
            await new Promise((resolve) => setTimeout(resolve, Math.max(0, 4_300 - (Date.now() - armedAt))));
            const still = await label();
            // En un equipo muy cargado, la segunda confirmación podría haber caducado por sí misma.
            if (Date.now() - rearmedAt < 3_900) assert.equal(still, '¿Seguro? Pulsa otra vez', 'el temporizador anterior desarma el reintento');
            await waitUntil(async () => await label() === 'Retirar del equipo' || null, driver, label);
            await focusOn(REMOVE, 'tras el rechazo');
            // Solo el aviso y los botones: las pestañas de la ficha ya se salían a lo ancho antes.
            assert.deepEqual(await execute(`return [...document.querySelectorAll('form.page .result.bad, form.page .actions, form.page .actions button')]
              .filter((el) => el.getBoundingClientRect().right > innerWidth + 1 || el.scrollWidth > el.clientWidth + 1).map((el) => el.textContent.trim())`),
            [], 'el aviso o los botones no caben a lo ancho');
            await audit('form.page .actions', 'ficha con el rechazo');
            await capture('rechazo');

            // 2. El corte pierde la petición: la ficha sigue al reconectar y se puede reintentar.
            await journey('failRemove("perdida", "guardada")');
            await arm('corte con la retirada perdida');
            await keys(enter);
            await alerts(CUT, 'retirada perdida');
            await focusOn(REMOVE, 'retirada perdida, sin conexión');
            await keys(enter + enter);
            assert.equal(await label(), 'Retirar del equipo', 'sin conexión se arma la confirmación');
            assert.equal(await removals(), 2, 'sin conexión se pide otra retirada');
            await capture('corte');
            assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
            await waitUntil(() => execute('return document.querySelector(arguments[0])?.getAttribute("aria-disabled") === "false"', [REMOVE]), driver, text);
            await focusOn(REMOVE, 'retirada perdida, al reconectar');
            assert.deepEqual(await team(), ['Coordi', 'Redactor']);

            // 3. El corte se come la respuesta de una retirada hecha: al reconectar se cierra la ficha.
            await arm('corte con la retirada hecha');
            await keys(enter);
            await alerts(CUT, 'retirada hecha sin respuesta');
            assert.deepEqual(await journey('saved'), ['Coordi']);
            assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
            await retired('al reconectar con el agente ya retirado');
            assert.equal(await removals(), 3, 'al reconectar se repite la retirada');
            await audit('.main-content', 'chat tras la retirada');
            await capture('retirado');
            if (width < 720) {
              await tabTo('button.nav-toggle');
              await keys(enter);
            }
            assert.deepEqual(await execute(`return [...document.querySelectorAll('.item.bot .name')].map((n) => n.textContent.trim())`), ['Coordi']);
            await capture('lateral');

            // 4. Sin corte, pero sin acuse ni eventos: la lectura de la lista evita un error falso.
            await reload();
            await openEditor();
            await journey('failRemove("sin-acuse")');
            await arm('retirada sin acuse');
            await keys(enter);
            await retired('retirada sin acuse');
            assert.equal(await removals(), 1);

            // 5. Con la ficha cerrada, ni el fallo ni el acierto cambian lo que se está viendo.
            await reload();
            for (const [failure, expected] of [[BUSY, ['Coordi', 'Redactor']], [null, ['Coordi']]] as const) {
              const step = failure ? 'fallo con la ficha cerrada' : 'retirada con la ficha cerrada';
              await openEditor();
              if (failure) await journey(`failRemove(${JSON.stringify(failure)})`);
              await journey('holdRemove(true)');
              await arm(step);
              await keys(enter);
              assert.equal(await label(), 'Retirando…', step);
              await toSettings();
              await journey('holdRemove(false)');
              if (failure) await waitUntil(async () => (await notices()).length > 0 || null, driver, text);
              else await waitUntil(async () => (await team()).length === 1 || null, driver, text);
              await settle();
              assert.deepEqual(await team(), expected, step);
              assert.equal((await journey('view()')).kind, 'settings', `${step}: cambia la vista`);
              // El aviso del fallo sigue hasta que la persona lo cierra; el acierto no añade otro.
              assert.deepEqual(await notices(), ['No se pudo confirmar la retirada de «Redactor». Comprueba si sigue en el equipo antes de repetirla.'], step);
              await capture(failure ? 'aviso-fuera' : 'retirado-fuera');
            }
            assert.deepEqual(problems, [], 'obstáculos de la retirada en Ajustes');
            return;
          }

          if (scenario === 'alta-ajustes-corte') {
            assert.equal(await execute('return innerWidth'), width);
            await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
            if (width < 720) {
              await tabTo('button.nav-toggle');
              await keys(enter);
            }
            await tabTo('.rail-item.settings');
            await keys(enter);
            await waitUntil(() => execute('return !!document.querySelector("#settings-title")'), driver, text);
            await tabUntil(labelled('Bots y permisos'), '«Bots y permisos»');
            await keys(enter);
            await tabUntil(labelled('+ Nuevo agente'), '«Nuevo agente»');
            await keys(enter);
            await tabUntil(`el.querySelector('.tname')?.textContent === 'Investigador'`, 'la plantilla Investigador');
            await keys(enter);
            await focusOn(NAME_FIELD, 'al elegir Investigador');
            await keys(NAME);
            await tabUntil(`el.matches('input[placeholder^="~/"]')`, 'el directorio de trabajo');
            await keys(WORKDIR);
            const filled = await form();
            assert.deepEqual([filled.name, filled.workdir, filled.template], [NAME, WORKDIR, true]);
            await tabUntil(`el.matches('${SUBMIT}')`, '«Crear agente»');

            for (const [mode, asked, saved] of [['loseCreate', 1, []], ['cutOnCreate', 2, [NAME]]] as const) {
              const step = mode === 'loseCreate' ? 'alta perdida' : 'alta guardada sin respuesta';
              await journey(`${mode}()`);
              await keys(enter);
              await alerts('Error: Conexión cortada', step);
              assert.equal(await journey('down'), true, `${step}: la conexión no llegó a cortarse`);
              await focusOn(SUBMIT, `${step}, sin conexión`);
              // Sin conexión, Intro no pide nada.
              await keys(enter);
              assert.equal((await journey('creations')).length, asked, `${step}: altas pedidas`);
              assert.deepEqual(await journey('saved'), ['Coordi', 'Redactor', ...saved], `${step}: agentes guardados`);
              await fits(`${step}, sin conexión`);
              await audit('.content', `${step}, sin conexión`);
              await capture(mode === 'loseCreate' ? 'perdida' : 'guardada');
              assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
              await waitUntil(() => execute('return document.querySelector(arguments[0])?.getAttribute("aria-disabled") !== "true"', [SUBMIT]), driver, text);
              await focusOn(SUBMIT, `${step}, al reconectar`);
              assert.deepEqual(await form(), filled, `${step}: el formulario pierde lo escrito`);
              await capture('reconectado');
            }

            // El reintento encuentra el agente guardado: ni otra alta ni duplicado, y se abre su chat.
            await keys(enter + enter);
            await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
            await soon(where, (v) => v.at.includes('#msg'));
            await focusOn('#msg', 'al recuperar el alta');
            await fits('el chat del agente recuperado');
            await audit('.main-content', 'chat del agente recuperado');
            await capture('recuperado');
            assert.equal((await journey('creations')).length, 2, 'el reintento repite el alta guardada');
            assert.deepEqual(await journey('saved'), ['Coordi', 'Redactor', NAME], 'agentes en el daemon');
            assert.deepEqual(await journey('team.map(({ name }) => name)'), ['Coordi', 'Redactor', NAME], 'agentes en la app');
            if (width < 720) {
              await tabTo('button.nav-toggle');
              await keys(enter);
            }
            await tabUntil(`el.matches('.item.bot') && el.querySelector('.name')?.textContent.trim() === '${NAME}'`, `${NAME} en el lateral`);
            assert.deepEqual(await execute(`return [...document.querySelectorAll('.item.bot .name')].map((n) => n.textContent.trim())`), ['Coordi', 'Redactor', NAME]);
            assert.equal(await execute('return document.activeElement.getAttribute("aria-current")'), 'page', 'el chat abierto no es el del agente recuperado');
            await capture('lateral');
            assert.deepEqual(problems, [], 'obstáculos del alta con cortes');
            return;
          }

          // 1. Del chat a «Ajustes → Bots y permisos → Nuevo agente»; a 480 px, por el menú.
          assert.equal(await execute('return innerWidth'), width);
          await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
          if (width < 720) {
            await tabTo('button.nav-toggle');
            await keys(enter);
          }
          await tabTo('.rail-item.settings');
          await keys(enter);
          await waitUntil(() => execute('return !!document.querySelector("#settings-title")'), driver, text);
          await focusOn('.search input', 'al abrir Ajustes');
          await tabUntil(labelled('Bots y permisos'), '«Bots y permisos»');
          await keys(enter);
          await focusOn('nav button[aria-current="true"]', 'al elegir «Bots y permisos»');
          await fits('la lista de bots');
          await tabUntil(labelled('+ Nuevo agente'), '«Nuevo agente»');
          await capture('lista');
          await keys(enter);
          await waitUntil(() => execute('return !!document.querySelector(".tcard")'), driver, text);
          // El panel es más alto que la ventana: basta con que el teclado siga desde él.
          expect((await where()).at === 'section.content', `al abrir «Nuevo agente», el foco queda en ${(await where()).at}`);
          await fits('las plantillas');
          await audit('.content', 'plantillas');

          // 2. «En blanco» abre el formulario; «Elegir otra plantilla» y «Atrás» vuelven sin perder el foco.
          await keys(TAB);
          await focusOn('.back', 'el primer Tab de las plantillas');
          await keys(TAB);
          await focusOn('.tcard.blank', 'el segundo Tab de las plantillas');
          await capture('plantillas');
          await keys(enter);
          await focusOn(NAME_FIELD, 'al elegir «En blanco»');
          await tabUntil(labelled('Elegir otra plantilla'), '«Elegir otra plantilla»', true);
          await keys(enter);
          await waitUntil(() => execute('return !!document.querySelector(".tcard")'), driver, text);
          await focusOn('.tcard.blank', 'al volver a las plantillas');
          await tabUntil(`el.querySelector('.tname')?.textContent === 'Investigador'`, 'la plantilla Investigador');
          await keys(enter);
          await focusOn(NAME_FIELD, 'al elegir Investigador');
          await fits('el formulario');
          await audit('.content', 'formulario');
          await capture('formulario');

          // 3. Sin nombre no se pide el alta: se dice junto al campo, también desde otra pestaña.
          await keys(enter);
          await alerts('Ponle un nombre.', 'nombre vacío');
          await focusOn(NAME_FIELD, 'con el nombre vacío');
          await capture('nombre-vacio');
          await tabUntil(`el.matches('[role="tab"]') && el.textContent.includes('SOUL.md')`, 'la pestaña Alma', true);
          await keys(enter);
          await tabUntil(`el.matches('${SUBMIT}')`, '«Crear agente»');
          await keys(enter);
          await alerts('Ponle un nombre.', 'nombre vacío desde Alma');
          await focusOn(NAME_FIELD, 'con el nombre vacío desde Alma');
          expect(await execute('return document.activeElement.getAttribute("aria-invalid") === "true" && !!document.getElementById(document.activeElement.getAttribute("aria-describedby"))?.matches("[role=alert]")'),
            'el campo del nombre no lleva su error asociado');
          await audit('.content', 'nombre vacío');
          assert.deepEqual(await journey('creations'), [], 'sin nombre se pide el alta');

          // 4. Formulario relleno y rechazo del daemon, con doble Intro mientras se guarda.
          if (!await execute('return document.activeElement.matches(arguments[0])', [NAME_FIELD])) await tabUntil(`el.matches('${NAME_FIELD}')`, 'el nombre', true);
          await keys(NAME);
          expect((await alert()).length === 0, 'al escribir el nombre sigue el aviso de que falta');
          await tabUntil(`el.matches('form.page select')`, 'el motor');
          await keys(DOWN);
          await tabUntil(`el.matches('input[placeholder^="~/"]')`, 'el directorio de trabajo');
          await keys(WORKDIR);
          await tabUntil(toggle('Adjuntar ficheros'), '«Adjuntar ficheros»');
          await keys(SPACE);
          const filled = await form();
          assert.deepEqual(filled, { name: NAME, engine: 'claude', workdir: WORKDIR, caps: ['Adjuntar ficheros', 'Recordar cosas'], template: true });
          await tabUntil(`el.matches('${SUBMIT}')`, '«Crear agente»');
          await journey(`failCreate(${JSON.stringify(REJECTED)}, ${JSON.stringify(REJECTED)})`);
          await journey('holdCreate(true)');
          await keys(enter + enter);
          await waitUntil(async () => (await journey('creations')).length > 0 || null, driver, text);
          await focusOn(SUBMIT, 'mientras se crea');
          assert.equal(await execute('return document.querySelector(arguments[0]).textContent.trim()', [SUBMIT]), 'Guardando…');
          await capture('guardando');
          await journey('holdCreate(false)');
          await alerts(REJECTED, 'rechazo del daemon');
          await focusOn(SUBMIT, 'tras el rechazo');
          assert.equal((await journey('creations')).length, 1, 'el doble Intro pide el alta dos veces');
          assert.deepEqual(await form(), filled, 'tras el rechazo, el formulario pierde lo escrito');
          await fits('el formulario con error');
          await audit('.content', 'rechazo del daemon');
          await capture('rechazo');

          // Enviado con Intro desde el nombre, arriba del todo, el aviso también se ve.
          await tabUntil(`el.matches('${NAME_FIELD}')`, 'el nombre', true);
          await keys(enter);
          await waitUntil(async () => (await journey('creations')).length === 2 || null, driver, text);
          await alerts(REJECTED, 'rechazo desde el nombre');
          expect((await where()).at !== 'body', 'tras el rechazo desde el nombre, el foco cae a la página');
          await capture('rechazo-desde-nombre');
          assert.deepEqual(await form(), filled, 'tras el segundo rechazo, el formulario pierde lo escrito');

          // 5. Reintento: un solo bot, su chat abierto y el foco en el campo de mensaje.
          if (!await execute('return document.activeElement.matches(arguments[0])', [SUBMIT])) await tabUntil(`el.matches('${SUBMIT}')`, '«Crear agente»');
          await keys(enter + enter);
          await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
          await soon(where, (v) => v.at.includes('#msg'));
          await focusOn('#msg', 'al completar el alta');
          await fits('el chat del agente nuevo');
          await audit('.main-content', 'chat del agente nuevo');
          await capture('creado');
          const requested = await journey('creations');
          assert.equal(requested.length, 3, 'el reintento pide el alta más de una vez');
          for (const spec of requested) {
            assert.deepEqual([spec.name, spec.engine, spec.workdir, spec.template, [...spec.capabilities].sort()],
              [NAME, 'claude', WORKDIR, 'researcher', ['attach_file', 'memory']]);
          }
          assert.deepEqual(await journey('team.map(({ name }) => name)'), ['Coordi', 'Redactor', NAME]);
          if (width < 720) {
            await tabTo('button.nav-toggle');
            await keys(enter);
          }
          await tabUntil(`el.matches('.item.bot') && el.querySelector('.name')?.textContent.trim() === '${NAME}'`, `${NAME} en el lateral`);
          assert.deepEqual(await execute(`return [...document.querySelectorAll('.item.bot .name')].map((n) => n.textContent.trim())`), ['Coordi', 'Redactor', NAME]);
          assert.equal(await execute('return document.activeElement.getAttribute("aria-current")'), 'page', 'el chat abierto no es el del agente nuevo');
          await capture('lateral');

          // 6. Otra alta, en blanco, cuyo chat aún no existe: se reintenta abrirlo, no crear el bot.
          await tabTo('.rail-item.settings');
          await keys(enter);
          await waitUntil(() => execute('return !!document.querySelector("#settings-title")'), driver, text);
          await tabUntil(labelled('Bots y permisos'), '«Bots y permisos»');
          await keys(enter);
          await tabUntil(labelled('+ Nuevo agente'), '«Nuevo agente»');
          await keys(enter);
          await tabTo('.tcard.blank');
          await keys(enter);
          await focusOn(NAME_FIELD, 'en la segunda alta');
          await journey('holdChannel()');
          await keys('Pluma' + enter);
          await alerts('Agente creado. No se pudo abrir su chat.', 'alta sin chat');
          await focusOn('form.page button[type="submit"]', 'tras un alta sin chat');
          assert.equal((await where()).text, 'Reintentar abrir el chat');
          await fits('el alta sin chat');
          await audit('.content', 'alta sin chat');
          await capture('sin-chat');
          await journey('releaseChannel()');
          await keys(enter);
          await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
          await focusOn('#msg', 'al abrir el chat de la segunda alta');
          assert.equal((await journey('creations')).length, 4, 'reintentar el chat repite el alta');
          assert.deepEqual(await journey('team.map(({ name }) => name)'), ['Coordi', 'Redactor', NAME, 'Pluma']);
          assert.deepEqual(problems, [], 'obstáculos del alta en Ajustes');
          return;
        }
        if (scenario === 'pr-listo') {
          const [A, B, C, D, E, F, G] = ['a1b2c3d', 'b2c3d4e', 'c3d4e5f', 'd4e5f6a', 'e5f6a7b', 'f6a7b8c', 'a7b8c9d'];
          const full = (short: string) => short.padEnd(40, '0');
          const [ASIDE, CARD, INBOX] = ['.tasks aside', 'section.inbox [data-card]', 'section.inbox'];
          const TO_INBOX = 'Ver «PR listo» en Te necesita';
          const content = (selector: string): Promise<string> => execute(
            `return document.querySelector(arguments[0])?.textContent.replace(/\\s+/g, ' ').trim() ?? ''`, [selector]);
          const shows = (selector: string, ...parts: string[]) => waitUntil(async () => {
            const value = await content(selector);
            return parts.every((part) => value.includes(part)) ? value : null;
          }, driver, () => content('.main-content'));
          /** Lo que anuncian las regiones vivas a la vista del lector de pantalla. */
          const announced = (): Promise<string> => execute(`return [...document.querySelectorAll('[role="status"], [role="alert"], [aria-live]')]
            .map((el) => el.textContent.replace(/\\s+/g, ' ').trim()).join(' | ')`);
          const tabToLabel = async (scope: string, label: string) => {
            for (let i = 0; i < 80; i++) {
              await keys(TAB);
              if (await execute(`const el = document.activeElement;
                return !!el.closest(arguments[0]) && (el.getAttribute('aria-label') ?? el.textContent).trim().startsWith(arguments[1])`, [scope, label])) return;
            }
            assert.fail(`Tab no alcanza «${label}» en ${scope}`);
          };
          /** El foco sigue dentro de `scope`, con indicador visible. */
          const keepsFocus = async (scope: string, step: string) => {
            await settle();
            const at = await where();
            // Con el foco en la lista, el indicador se pinta en la tarjeta elegida.
            const ring = at.ring || await execute(`const item = document.activeElement.querySelector(':scope:focus-visible > .item.selected');
              return !!item && getComputedStyle(item).outlineStyle !== 'none'`);
            expect(await execute('return !!document.activeElement.closest(arguments[0])', [scope]) && ring,
              `${step}: el foco queda en ${at.at} («${at.text}», indicador: ${ring})`);
          };
          const warns = async (from: string, to: string, step: string) => {
            const said = await soon(announced, (v) => v.includes(`ha cambiado de ${from} a ${to}`));
            expect(said.includes(`ha cambiado de ${from} a ${to}`), `${step}: no se anuncia el cambio de ${from} a ${to}: «${said}»`);
          };
          const selectedKey = (): Promise<string | null> => execute(`return document.querySelector('section.inbox li[aria-current="true"]')?.dataset.attentionKey ?? null`);
          const confirmMerge = async () => {
            await tabToLabel(CARD, 'Fusionar');
            await pause();
            await keys(enter);
            // Repetir Intro no fusiona: el foco va a «Cancelar».
            assert.equal((await where()).text, 'Cancelar');
            await shiftTab();
            assert.equal((await where()).text, 'Sí, fusionar');
          };

          // 1. Solo con teclado, del chat a Tareas y al detalle del PR.
          assert.equal(await execute('return innerWidth'), width);
          await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
          await journey('readyPr()');
          if (width < 720) {
            await tabTo('button.nav-toggle');
            await keys(enter);
          }
          await tabTo('.rail-item[aria-label^="Tareas"]');
          await keys(enter);
          const boardCard = '.board article:has(#task-title-tarea-saludo)';
          assert.match(await shows(boardCard, 'Comprobaciones · En verde'), /espera tu aprobación.*Añadir el saludo a la portada.*PR #42/);
          await tabTo('#task-title-tarea-saludo');
          const title = await where();
          assert.ok(title.ring && title.inView, 'la tarjeta enfocada no se ve');
          await keys(enter);
          await waitUntil(() => execute('return !!document.querySelector(arguments[0])', [`${ASIDE} [role="tab"]`]), driver, text);
          await tabToLabel(`${ASIDE} [role="tab"]`, 'PR listo');
          await keys(enter);
          await shows(ASIDE, A, 'Comprobaciones del servidor en verde', 'Saluda por su nombre', 'Sin conflictos');
          await accessible(ASIDE, 'detalle del PR');
          await capture('tareas');

          await tabToLabel(ASIDE, 'Recargar');
          await keys(enter);
          await shows(ASIDE, A, 'Comprobaciones del servidor en verde');
          await keepsFocus(ASIDE, 'al recargar el PR en Tareas');

          // 2. Commit nuevo con el foco en el detalle.
          await tabToLabel(ASIDE, TO_INBOX);
          await journey(`pushPr('${B}')`);
          await shows(ASIDE, B, `versión ${B}`);
          await keepsFocus(ASIDE, 'al cambiar la cabecera en Tareas');
          await warns(A, B, 'en Tareas');
          await capture('tareas-cambia');

          // 3. La tarjeta: resumen, CI y SHA corto.
          await tabToLabel(ASIDE, TO_INBOX);
          await keys(enter);
          const ready = await shows(CARD, B, 'Comprobaciones en verde');
          assert.ok(ready.includes(`Saluda por su nombre a quien entra (versión ${B})`) && ready.includes(`Fusionar ${B}`), ready);
          await keepsFocus(INBOX, 'al abrir la tarjeta');
          await accessible(INBOX, 'tarjeta');
          await capture('tarjeta');

          // 4. Commit nuevo mientras se confirma, con otro PR que pasa a ir delante.
          await tabToLabel(CARD, 'Fusionar');
          await keys(enter);
          assert.equal((await where()).text, 'Cancelar');
          await journey('otherPr()');
          await waitUntil(() => execute(`return document.querySelectorAll('section.inbox li[data-attention-key]').length === 2`), driver, text);
          expect((await where()).text === 'Cancelar', `al llegar otro PR, la confirmación pierde el foco: «${(await where()).text}»`);
          await capture('confirmar');
          await journey(`pushPr('${C}')`);
          await waitUntil(() => execute('return !document.querySelector(arguments[0])', [`[data-attention-key$="${full(B)}"]`]), driver, text);
          const chosen = await selectedKey();
          expect(chosen === `pr_ready:tarea-saludo:${full(C)}`, `al cambiar la cabecera, la bandeja elige otro PR: ${chosen}`);
          await keepsFocus(CARD, 'al cambiar la cabecera durante la confirmación');
          await warns(B, C, 'durante la confirmación');
          const changed = await shows(CARD, C, 'Comprobaciones en verde');
          expect(changed.includes(`ha cambiado de ${B} a ${C}`), `la tarjeta no avisa del cambio: «${changed}»`);
          assert.ok(!changed.includes('Sí, fusionar'), 'la confirmación pasa a la versión nueva');
          assert.deepEqual(await journey('mergeRequests'), []);
          await accessible(INBOX, 'cabecera cambiada');
          await capture('tarjeta-cambia');

          // 5. La cabecera cambia sin que la app lo sepa: el daemon se niega. Doble Intro envía una vez.
          await confirmMerge();
          await journey(`pushPr('${D}', 'callado')`);
          await journey('holdMerge(true)');
          await keys(enter + enter);
          await waitUntil(async () => (await journey('mergeRequests')).length > 0 || null, driver, text);
          await keepsFocus(CARD, 'mientras se fusiona');
          assert.equal(await execute('return window.__journey.view().kind'), 'inbox', 'el segundo Intro sale de la tarjeta');
          await capture('fusionando');
          await journey('holdMerge(false)');
          await shows(`${INBOX} [role="alert"]`, `la cabecera del PR #42 ha cambiado: aprobaste ${C} y ahora es ${D}`);
          await shows(CARD, D, 'Comprobaciones en verde');
          await keepsFocus(CARD, 'tras negarse el daemon');
          assert.deepEqual(await journey('mergeRequests'), [full(C)]);
          assert.deepEqual(await journey('merged'), []);
          await capture('negada');

          // 6. La forja no contesta: se dice qué hacer, sin pedir a la vez que se reintente.
          await journey('timeoutMerge(true)');
          await confirmMerge();
          await keys(enter);
          const timedOut = await shows(`${INBOX} [role="alert"]`, 'la forja no respondió a tiempo');
          expect(timedOut.endsWith('mira el PR antes de volver a intentarlo.'), `el fallo de la forja dice «${timedOut}»`);
          await keepsFocus(CARD, 'tras fallar la forja');
          await journey('timeoutMerge(false)');

          // 7. El PR ya es otro pero la bandeja aún trae el anterior: el botón conserva el foco y no actúa.
          await tabToLabel(CARD, 'Fusionar');
          await journey(`pushPr('${E}', 'sin-bandeja')`);
          await shows(CARD, `ha cambiado de ${D} a ${E}`);
          await keepsFocus(CARD, 'con la bandeja sin poner al día');
          expect((await where()).text === `Fusionar ${D}`, `con la bandeja sin poner al día, el foco pasa a «${(await where()).text}»`);
          await warns(D, E, 'con la bandeja sin poner al día');
          await keys(enter);
          assert.ok(!(await content(CARD)).includes('Sí, fusionar'), 'se puede confirmar una cabecera caducada');
          await capture('caducada');
          await journey('noticePr()');
          await shows(CARD, E, 'Comprobaciones en verde');
          await keepsFocus(CARD, 'al ponerse al día la bandeja');

          // 8. La versión nueva aún no está lista: el aviso sale de la bandeja y se dice por qué.
          await tabToLabel(CARD, 'Fusionar');
          await journey(`pushPr('${F}', 'sin-listo')`);
          await waitUntil(() => execute(`return !document.querySelector('[data-attention-key^="pr_ready:tarea-saludo"]')`), driver, text);
          await keepsFocus(INBOX, 'al salir el PR de la bandeja');
          await warns(E, F, 'al salir de la bandeja');
          await capture('sale-de-la-bandeja');
          await journey(`pushPr('${G}')`);
          await waitUntil(() => execute(`return !!document.querySelector('[data-attention-key^="pr_ready:tarea-saludo"]')`), driver, text);
          await keys(String.fromCharCode(0xE015)); // Flecha abajo
          await shows(CARD, G, 'Comprobaciones en verde');

          // 9. «Ver cambios» vuelve a Tareas y, de allí, se fusiona la versión que se ve, una vez.
          await tabToLabel(CARD, 'Ver cambios');
          await keys(enter);
          await shows(ASIDE, G, 'Comprobaciones del servidor en verde');
          await keepsFocus(ASIDE, 'tras «Ver cambios»');
          await capture('ver-cambios');
          await tabToLabel(ASIDE, TO_INBOX);
          await keys(enter);
          await shows(CARD, G, 'Comprobaciones en verde');
          await confirmMerge();
          await keys(enter);
          await waitUntil(() => execute(`return !document.querySelector('[data-attention-key^="pr_ready:tarea-saludo"]')`), driver, text);
          await keepsFocus(INBOX, 'al fusionar');
          assert.deepEqual(await journey('merged'), [full(G)]);
          assert.deepEqual(await journey('mergeRequests'), [full(C), full(D), full(G)]);
          assert.deepEqual(problems, [], 'obstáculos de «PR listo»');
          return;
        }
        if (scenario === 'pendiente-secreto' || scenario === 'pendiente-pregunta') {
          const [isSecret, sendType] = scenario === 'pendiente-secreto' ? [true, 'provide_secret'] : [false, 'answer_question'];
          // Ficticio; el mismo que espera la galería (`SECRET_VALUE`).
          const VALUE = isSecret ? 'valor-ficticio-de-prueba' : 'La sala grande, mejor';
          const ESCAPE = String.fromCharCode(0xE00C);
          const sends = (): Promise<number> => journey(`requests.filter((r) => r === "${sendType}").length`);
          const answered = (): Promise<number> => journey(isSecret ? 'secretDeliveries.length' : 'answers.length');
          assert.equal(await execute('return innerWidth'), width);
          await waitUntil(() => execute('return !!document.querySelector("#msg") && !!document.querySelector(".welcome")'), driver, text);
          // Vigila cada cambio del DOM: un anuncio que dura un instante también cuenta.
          if (isSecret) {
            await execute(`const value = arguments[0];
              window.__leaks = [];
              const check = () => { if (document.documentElement.outerHTML.includes(value)) window.__leaks.push('DOM'); };
              new MutationObserver(check).observe(document.documentElement, { subtree: true, childList: true, characterData: true, attributes: true });
              return true;`, [VALUE]);
          }
          const noLeaks = async (step: string) => {
            if (!isSecret) return;
            assert.deepEqual(await execute(`const value = arguments[0];
              const stored = [localStorage, sessionStorage].some((s) => JSON.stringify({ ...s }).includes(value));
              const shown = [...document.querySelectorAll('input, textarea')].some((el) => el.type !== 'password' && el.value.includes(value));
              return [...new Set(window.__leaks), ...(stored ? ['almacenamiento'] : []), ...(shown ? ['campo visible'] : [])];`, [VALUE]),
            [], `${step}: el valor del secreto queda a la vista`);
          };
          /** El recorrido entero en una tarjeta: `card` la contiene y `field` es su campo. */
          const answerWithKeyboard = async (where_: 'chat' | 'bandeja', card: string, field: string) => {
            const step = (name: string) => `${where_}, ${name}`;
            const state = () => execute(`const el = document.querySelector(arguments[0]);
              return el && { focused: document.activeElement === el, value: el.value, readonly: el.readOnly };`, [field]);
            // En «Te necesita», el error de una pregunta va en la cabecera y el del secreto, en su campo.
            const alerts = (): Promise<string> => execute(`const root = document.querySelector(arguments[0]);
              return [...((root?.closest('section.inbox') ?? root)?.querySelectorAll('[role="alert"]') ?? [])].map((el) => el.textContent.trim()).join(' | ');`, [card]);
            const ready = { focused: true, value: VALUE, readonly: false };
            const before = { sends: await sends(), answered: await answered() };
            await waitUntil(() => execute('return !!document.querySelector(arguments[0])', [field]), driver, text);
            await tabTo(field);
            await accessible(card, step('pendiente'));
            await capture(`${where_}-pendiente`);

            if (isSecret) {
              // Demasiado corto: se dice y no sale nada.
              await keys(`corto${enter}`);
              assert.match(await alerts(), /al menos 8 caracteres/, step('corto'));
              assert.equal(await sends(), before.sends, step('un valor corto se envía'));
            } else {
              await keys('a medias');
            }
            // Escape borra lo escrito sin cerrar el panel ni enviar nada.
            await keys(ESCAPE);
            const cleared = await state();
            assert.ok(cleared, step('Escape cierra la tarjeta'));
            assert.equal(cleared.value, '', step('Escape no borra lo escrito'));
            assert.equal(await alerts(), '', step('Escape deja el aviso'));
            // En la bandeja, Escape en una respuesta devuelve el foco a la lista.
            if (!cleared.focused) await tabTo(field);

            // Doble Intro con el envío en vuelo: sale uno, lo escrito no se puede cambiar y el foco sigue.
            if (isSecret) await journey('failDelivery("eco")');
            else await journey('failAnswer(true)');
            await journey('holdResponses(true)');
            await keys(`${VALUE}${enter}${enter}`);
            assert.deepEqual(await state(), { ...ready, readonly: true }, step('durante el envío'));
            await keys(`x${enter}`);
            assert.deepEqual(await state(), { ...ready, readonly: true }, step('se puede escribir durante el envío'));
            assert.equal(await sends(), before.sends + 1, step('el doble Intro envía dos veces'));
            if (isSecret) {
              assert.ok((await execute(`return [...document.querySelectorAll(arguments[0] + ' [role="status"]')].map((el) => el.textContent.trim())`, [card]))
                .includes('Guardando en el llavero…'), step('el envío no se anuncia'));
            }
            await noLeaks(step('durante el envío'));
            await capture(`${where_}-enviando`);

            // El fallo se anuncia y se puede reintentar desde el mismo campo.
            await journey('holdResponses(false)');
            const failed = await waitUntil(async () => (await alerts()) || null, driver, text);
            assert.match(failed, /volver a intentarlo/, step('error'));
            assert.deepEqual(await state(), ready, step('tras el error'));
            await noLeaks(step('tras el error'));
            await accessible(card, step('error'));
            await capture(`${where_}-error`);
            await journey('failAnswer(false)');

            // Corte: no sale nada, se dice y, al reconectar, lo escrito y el foco siguen ahí.
            if (isSecret) {
              await journey('failDelivery("perdido")');
              await keys(enter);
              assert.match(await waitUntil(async () => (await alerts()).includes('Se cortó la conexión') ? alerts() : null, driver, text),
                /no se sabe si llegó/, step('corte'));
            } else {
              await journey('cut()');
            }
            await waitUntil(async () => (await state())?.readonly || null, driver, state);
            const during = await sends();
            assert.deepEqual(await state(), { ...ready, readonly: true }, step('durante el corte'));
            await keys(enter);
            assert.equal(await sends(), during, step('sin conexión sale un envío'));
            if (isSecret || where_ === 'chat') assert.match(await alerts(), /Sin conexión con omabotd: no se ha enviado nada/, step('sin conexión'));
            await noLeaks(step('durante el corte'));
            await capture(`${where_}-corte`);
            assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
            await waitUntil(async () => (await state())?.readonly === false || null, driver, state);
            await settle();
            assert.deepEqual(await state(), ready, step('al reconectar'));

            // Reintento con Intro: llega una vez, la tarjeta se va y el foco no cae en la página.
            await keys(enter);
            await waitUntil(() => execute('return !document.querySelector(arguments[0])', [field]), driver, alerts);
            await settle();
            assert.equal(await answered(), before.answered + 1, step('la respuesta no llega una sola vez'));
            assert.equal(await sends(), during + 1, step('el reintento sale más de una vez'));
            const landed = await where();
            assert.ok(where_ === 'chat' ? landed.at.startsWith('textarea#msg')
              : await execute(`return document.activeElement !== document.body && !!document.activeElement.closest('#right-panel section.inbox')`),
            step(`al terminar, el foco queda en ${landed.at}`));
            await noLeaks(step('al terminar'));
            await capture(`${where_}-enviado`);
          };

          const inChat = '.main-content section.question';
          if (isSecret) {
            await journey('askSecret()');
            await answerWithKeyboard('chat', inChat, `${inChat} input[type="password"]`);
            // Acuse perdido: el daemon lo guardó. Al reconectar, la petición ya no está y no se repite.
            await journey('askSecret()');
            await tabTo(`${inChat} input[type="password"]`);
            await journey('failDelivery("recibido")');
            await keys(`${VALUE}${enter}`);
            await waitUntil(() => journey('down'), driver, text);
            assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
            await waitUntil(() => execute('return !document.querySelector(arguments[0])', [inChat]), driver, text);
            await settle();
            assert.ok((await where()).at.startsWith('textarea#msg'), 'tras perder el acuse, el foco cae en la página');
            await noLeaks('acuse perdido');
            assert.deepEqual(await journey('secretDeliveries'), [true, true]);
          } else {
            await journey('askOther()');
            await answerWithKeyboard('chat', inChat, `${inChat} input[aria-label="Respuesta"]`);
          }

          await journey(isSecret ? 'askSecret()' : 'ask(true)');
          await tabTo('#right-panel-toggle');
          await keys(enter);
          await waitUntil(() => focused('#right-tab-bot'), driver, () => execute('return document.activeElement.id'));
          await keys(RIGHT); // «Te necesita»
          const inInbox = '#right-panel li[aria-current="true"]';
          await answerWithKeyboard('bandeja', inInbox, isSecret ? `${inInbox} input[type="password"]` : `${inInbox} input[aria-label="Respuesta"]`);
          if (isSecret) {
            // «No dárselo» con Intro: una sola respuesta y ninguna entrega más.
            await journey('askSecret()');
            const refuse = `${inInbox} form.secret button[type="button"]`;
            await waitUntil(() => execute('return !!document.querySelector(arguments[0])', [refuse]), driver, text);
            await tabTo(refuse);
            await pause();
            await keys(enter + enter);
            await waitUntil(() => execute('return !document.querySelector(arguments[0])', [refuse]), driver, text);
            assert.deepEqual(await journey('answers.map((a) => a.answer)'), ['No']);
            assert.deepEqual(await journey('secretDeliveries'), [true, true, true]);
            await noLeaks('al rechazar');
          } else {
            assert.deepEqual(await journey('answers.map((a) => a.answer)'), [VALUE, VALUE]);
          }
          return;
        }
        if (scenario === 'sin-motores') {
          // Solo Tab, Mayús+Tab e Intro desde el foco inicial de la bienvenida, sin clics ni focus().
          const evidence: Record<string, unknown> = {};
          const note = async (step: string) => {
            evidence[step] = await where();
            if (captures) await writeFile(path.join(captures, `sin-motores-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            return evidence[step] as Focus;
          };
          const guideText = (): Promise<string> => execute(`return document.querySelector('main.guide')?.innerText.replace(/\\s+/g, ' ').trim() ?? ''`);
          const engineReads = (): Promise<number> => journey('requests.filter((r) => r === "list_engines").length');
          const loading = (): Promise<boolean> => execute(`return !!document.querySelector('main.guide')?.textContent.includes('Comprobando motores')`);
          assert.equal(await execute('return innerWidth'), width);
          await waitUntil(async () => (await guideText()).includes('no se encontró ningún motor') && !(await loading()) || null, driver, guideText);
          await settle();
          const initial = await note('inicio');
          assert.ok(initial.at.startsWith('h1#guide-title'), `al abrir, el foco queda en ${initial.at} («${initial.text}»)`);
          assert.equal(initial.text, '¿Con qué IA quieres trabajar?');
          const shown = await guideText();
          for (const text of [
            'No hay datos del catálogo de motores: no se encontró ningún motor. Esto no significa que falte iniciar sesión',
            'Puedes pulsar «Saltar» para abrir el chat con tu asistente sin cambiar el motor.',
            'Retoma la guía en Ajustes → General → Retomar la guía; para configurar la IA directamente, ve a Ajustes → Motores → Modelos.',
            'Para preparar el primer equipo, ve a Ajustes → Bots y permisos → Preparar el equipo.',
          ]) assert.ok(shown.includes(text), `sin motores falta «${text}»: «${shown}»`);
          assert.equal(await execute(`return document.querySelectorAll('main.guide .engine-card').length`), 0, 'sin motores se muestra una tarjeta de motor');
          // Todo el texto de la guía cabe a lo ancho: nada cortado ni con desplazamiento lateral.
          assert.equal(await execute(`return document.documentElement.scrollWidth <= innerWidth
            && [...document.querySelectorAll('main.guide p, main.guide button')].every((el) => el.scrollWidth <= el.clientWidth + 1
              && el.getBoundingClientRect().right <= innerWidth + 1)`), true, 'la guía sin motores no cabe a lo ancho');
          await capture('vacio');

          // Tab: del título a «Volver a comprobar», con foco visible.
          await keys(TAB);
          const recheck = await note('tab-1');
          assert.equal(recheck.text, 'Volver a comprobar', `Tab desde el título llega a ${recheck.at} («${recheck.text}»)`);
          assert.ok(recheck.ring && recheck.inView, `«Volver a comprobar» sin indicador (${recheck.ring}) o fuera de la ventana (${recheck.inView})`);
          // Intro vuelve a leer el catálogo, lo dice y deja el foco donde estaba.
          const readsBefore = await engineReads();
          await keys(enter);
          await waitUntil(async () => (await engineReads()) > readsBefore && !(await loading()) || null, driver, guideText);
          const status = await soon(guideText, (v) => v.includes('La comprobación terminó, pero no hay motores en el catálogo.'));
          await settle();
          const afterRecheck = await note('tras-volver-a-comprobar');
          await capture('comprobado');
          assert.ok(status.includes('La comprobación terminó, pero no hay motores en el catálogo.'), `tras volver a comprobar, la guía dice «${status}»`);
          assert.ok(status.includes('Esto no significa que falte iniciar sesión'), 'tras volver a comprobar desaparece la guía para continuar');
          assert.equal(afterRecheck.text, 'Volver a comprobar', `tras volver a comprobar, el foco pasa a ${afterRecheck.at} («${afterRecheck.text}»)`);
          assert.ok(afterRecheck.ring && afterRecheck.inView, 'tras volver a comprobar, el foco no se ve');

          // Tab llega a «Saltar»; Mayús+Tab vuelve a «Volver a comprobar».
          await keys(TAB);
          const skip = await note('tab-2');
          assert.equal(skip.text, 'Saltar', `Tab tras «Volver a comprobar» llega a ${skip.at} («${skip.text}»)`);
          assert.ok(skip.ring && skip.inView, `«Saltar» sin indicador (${skip.ring}) o fuera de la ventana (${skip.inView})`);
          await capture('saltar');
          await shiftTab();
          const back = await note('mayus-tab');
          assert.equal(back.text, 'Volver a comprobar', `Mayús+Tab desde «Saltar» llega a ${back.at} («${back.text}»)`);
          assert.ok(back.ring && back.inView, 'Mayús+Tab deja el foco sin indicador o fuera de la ventana');
          await keys(TAB);
          assert.equal((await note('tab-3')).text, 'Saltar');

          // Intro en «Saltar» abre el chat con Coordi sin cambiar su motor ni enviar nada.
          await keys(enter);
          await waitUntil(() => execute('return document.querySelector("#msg") ? true : null'), driver, text);
          await settle();
          const chat = await note('tras-saltar');
          await capture('chat');
          // El foco lo pone la app, no la tecla: el campo no casa con :focus-visible, así que se
          // exige el destino y que esté en la ventana, no el anillo.
          assert.ok(chat.at.startsWith('textarea#msg') || chat.at.startsWith('input#msg'), `tras «Saltar», el foco queda en ${chat.at} («${chat.text}»)`);
          assert.equal(chat.inView, true, 'tras «Saltar», el campo del chat enfocado no cabe en la ventana');
          assert.equal(await execute('return document.activeElement.value'), '', 'tras «Saltar», el campo del chat trae texto');
          assert.equal(await execute('return document.querySelector("main.guide") === null'), true, 'tras «Saltar» sigue la guía');
          assert.deepEqual(await journey('requests.filter((r) => r === "update_bot" || r === "create_bot")'), [], '«Saltar» cambia o crea bots');
          assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'default' }], '«Saltar» cambia el motor de Coordi');
          assert.deepEqual(await journey('sent'), [], '«Saltar» envía mensajes');
          return;
        }
        if (scenario === 'sesion-recuperada') {
          // Claude Code instalado sin sesión. Solo Tab, Mayús+Tab e Intro, sin clics ni focus(): la
          // sesión se inicia fuera (`login()`), sin recargar la página ni reiniciar nada.
          const evidence: Record<string, unknown> = {};
          type Seen = Focus & { covered: boolean };
          /** Dónde está el foco y si otro elemento tapa su centro. */
          const note = async (step: string): Promise<Seen> => {
            const covered = await execute(`
              const el = document.activeElement;
              if (el === document.body) return true;
              const r = el.getBoundingClientRect();
              const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
              return !hit || !(el === hit || el.contains(hit));`);
            evidence[step] = { ...(await where()), covered };
            if (captures) {
              await mkdir(captures, { recursive: true });
              await writeFile(path.join(captures, `sesion-recuperada-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            }
            return evidence[step] as Seen;
          };
          const guideText = (): Promise<string> => execute(`return document.querySelector('main.guide')?.innerText.replace(/\\s+/g, ' ').trim() ?? ''`);
          const engineReads = (): Promise<number> => journey('requests.filter((r) => r === "list_engines").length');
          const loading = (): Promise<boolean> => execute(`return !!document.querySelector('main.guide')?.textContent.includes('Comprobando motores')`);
          const useButtons = (): Promise<number> => execute(`return [...document.querySelectorAll('main.guide button')].filter((b) => b.textContent.trim() === 'Usar esta IA').length`);
          /** Todo cabe a lo ancho: sin desplazamiento lateral ni textos o botones cortados. */
          const fitsWidth = (): Promise<boolean> => execute(`return document.documentElement.scrollWidth <= innerWidth
            && [...document.querySelectorAll('main.guide p, main.guide button, main.guide summary, main.guide pre')].every((el) =>
              el.getBoundingClientRect().right <= innerWidth + 1 && (el.tagName === 'PRE' || el.scrollWidth <= el.clientWidth + 1))`);
          const visibleOn = (step: string, seen: Seen, label: string, ring = true) => {
            assert.equal(seen.text, label, `${step}: el foco está en ${seen.at} («${seen.text}»)`);
            assert.ok(seen.inView && !seen.covered, `${step}: «${label}» fuera de la ventana (${seen.inView}) o tapado (${seen.covered})`);
            if (ring) assert.ok(seen.ring, `${step}: «${label}» sin indicador de foco`);
          };
          /** Intro en «Volver a comprobar»: espera la lectura nueva y su aviso. */
          const recheck = async (status: string) => {
            const before = await engineReads();
            await keys(enter);
            await waitUntil(async () => (await engineReads()) > before && !(await loading()) || null, driver, guideText);
            const shown = await soon(guideText, (v) => v.includes(status));
            await settle();
            assert.ok(shown.includes(status), `tras volver a comprobar falta «${status}»: «${shown}»`);
          };

          assert.equal(await execute('return innerWidth'), width);
          await waitUntil(async () => (await guideText()).includes('Falta iniciar sesión') && !(await loading()) || null, driver, guideText);
          await settle();
          const initial = await note('inicio');
          assert.ok(initial.at.startsWith('h1#guide-title'), `al abrir, el foco queda en ${initial.at} («${initial.text}»)`);
          assert.equal(initial.text, '¿Con qué IA quieres trabajar?');
          const shown = await guideText();
          for (const text of ['Necesitan un paso', 'Claude Code', 'Falta iniciar sesión',
            'Vuelve aquí sin reiniciar omaBOT y pulsa «Volver a comprobar». Cuando esté lista, pulsa «Usar esta IA».',
          ]) assert.ok(shown.includes(text), `sin sesión falta «${text}»: «${shown}»`);
          assert.equal(await useButtons(), 0, 'sin sesión ya se ofrece «Usar esta IA»');
          assert.equal(await fitsWidth(), true, 'la guía sin sesión no cabe a lo ancho');
          await capture('sin-sesion');

          // Tab llega a «Volver a comprobar» y después a «Cómo iniciar sesión», que se abre con Intro.
          await keys(TAB);
          visibleOn('tab-1', await note('tab-1'), 'Volver a comprobar');
          await keys(TAB);
          visibleOn('tab-2', await note('tab-2'), 'Cómo iniciar sesión');
          // La primera tarjeta llega desplegada sin IA lista: no hace falta Intro ni clic.
          assert.equal(await execute(`return document.activeElement.closest('details')?.open ?? false`), true, '«Cómo iniciar sesión» no viene desplegada');
          const howTo = await guideText();
          assert.ok(howTo.includes('claude auth login'), `«Cómo iniciar sesión» no muestra la orden: «${howTo}»`);
          assert.equal(await fitsWidth(), true, 'con la orden abierta, la guía no cabe a lo ancho');
          await capture('orden');
          await shiftTab();
          visibleOn('mayus-tab', await note('mayus-tab'), 'Volver a comprobar');

          // Reintento antes de iniciar sesión: nada cambia y el foco sigue en el botón.
          await recheck('Comprobación terminada. No ha cambiado el estado de los motores.');
          visibleOn('reintento-sin-sesion', await note('reintento-sin-sesion'), 'Volver a comprobar');
          assert.equal(await useButtons(), 0, 'el reintento sin sesión ofrece «Usar esta IA»');

          // La persona inicia sesión en una terminal; Intro otra vez y Claude Code queda lista.
          await journey('login()');
          await recheck('Claude Code ya se puede elegir.');
          const recovered = await note('tras-iniciar-sesion');
          visibleOn('tras-iniciar-sesion', recovered, 'Volver a comprobar');
          const ready = await guideText();
          for (const text of ['Listas para usar', 'Lista', 'Propuesta']) assert.ok(ready.includes(text), `tras iniciar sesión falta «${text}»: «${ready}»`);
          assert.ok(!ready.includes('Falta iniciar sesión') && !ready.includes('Necesitan un paso'), `tras iniciar sesión sigue pendiente: «${ready}»`);
          assert.equal(await useButtons(), 1, 'tras iniciar sesión no aparece «Usar esta IA»');
          assert.equal(await fitsWidth(), true, 'la guía con la IA lista no cabe a lo ancho');
          await capture('lista');

          // Paso 1 → 2: Tab llega a «Usar esta IA»; Intro lleva al título del paso de acceso.
          await keys(TAB);
          visibleOn('tab-usar', await note('tab-usar'), 'Usar esta IA');
          await keys(enter);
          await waitUntil(async () => (await guideText()).includes('Claude Code ya tiene acceso.') || null, driver, guideText);
          await settle();
          // El foco lo pone la app en el título del paso: se exige el destino, no el anillo.
          visibleOn('paso-acceso', await note('paso-acceso'), 'Prepara el acceso', false);
          await capture('acceso');
          await keys(TAB);
          visibleOn('tab-siguiente', await note('tab-siguiente'), 'Siguiente');

          // Paso 2 → 3: Intro en «Siguiente»; Tab pasa por el nombre y la mascota y llega a «Abrir el chat».
          await keys(enter);
          await waitUntil(async () => (await guideText()).includes('Forma de la mascota') || null, driver, guideText);
          await settle();
          visibleOn('paso-coordi', await note('paso-coordi'), 'Ponle nombre a tu asistente', false);
          // Primero, su nombre; luego, «Sorpréndeme», cuatro ideas y «Otras ideas».
          await keys(TAB);
          assert.equal(await execute(`return document.activeElement.id`), 'guide-name', 'Tab desde el título no llega al nombre');
          await keys('Coordi');
          for (let i = 0; i < 7; i++) await keys(TAB);
          const mascot = await note('tab-mascota');
          // La forma se elige con un grupo de opciones: una sola parada de Tab y flechas dentro.
          assert.equal(await execute(`return document.activeElement.matches('#guide-mascot input[type=radio]:checked')`), true,
            `Tab desde las ideas llega a ${mascot.at} («${mascot.text}»)`);
          assert.ok(mascot.inView && !mascot.covered && mascot.ring, 'la mascota sin foco visible, fuera de la ventana o tapada');
          await keys(TAB);
          visibleOn('tab-abrir', await note('tab-abrir'), 'Abrir el chat');
          assert.equal(await fitsWidth(), true, 'el último paso no cabe a lo ancho');
          await capture('coordi');
          assert.deepEqual(await journey('requests.filter((r) => r === "update_bot" || r === "create_bot")'), [], 'la guía guarda antes de «Abrir el chat»');

          // Intro abre el chat con Coordi ya con Claude Code y el foco en el campo de mensaje.
          await keys(enter);
          await waitUntil(async () => execute('return !!document.querySelector("#msg") && document.querySelector("main.guide") === null') || null, driver, text);
          await waitUntil(async () => (await text()).includes('Prueba tu primer encargo') || null, driver, text);
          await settle();
          const chat = await note('chat');
          await capture('chat');
          assert.ok(chat.at.startsWith('textarea#msg') || chat.at.startsWith('input#msg'), `tras «Abrir el chat», el foco queda en ${chat.at} («${chat.text}»)`);
          assert.ok(chat.inView && !chat.covered, 'tras «Abrir el chat», el campo del chat no se ve o está tapado');
          assert.equal(await execute('return document.activeElement.value'), '', 'tras «Abrir el chat», el campo trae texto');
          assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'claude' }], 'Coordi no queda con Claude Code');
          assert.deepEqual(await journey('requests.filter((r) => r === "update_bot" || r === "create_bot")'), ['update_bot'], 'la guía no guarda una sola vez');
          assert.deepEqual(await journey('sent'), [], 'completar la guía envía mensajes');
          return;
        }
        if (scenario === 'ollama-sin-modelo') {
          // Solo Ollama, disponible y sin modelos (#1066, #1074). Solo Tab, Mayús+Tab, flechas e Intro,
          // sin clics ni focus(): el modelo se descarga fuera (`pullModel()`), sin recargar la página.
          const evidence: Record<string, unknown> = {};
          type Seen = Focus & { covered: boolean };
          const note = async (step: string): Promise<Seen> => {
            const covered = await execute(`
              const el = document.activeElement;
              if (el === document.body) return true;
              const r = el.getBoundingClientRect();
              const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
              return !hit || !(el === hit || el.contains(hit));`);
            evidence[step] = { ...(await where()), covered };
            if (captures) {
              await mkdir(captures, { recursive: true });
              await writeFile(path.join(captures, `ollama-sin-modelo-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            }
            return evidence[step] as Seen;
          };
          const guideText = (): Promise<string> => execute(`return document.querySelector('main.guide')?.innerText.replace(/\\s+/g, ' ').trim() ?? ''`);
          const statusText = (): Promise<string> => execute(`return [...document.querySelectorAll('main.guide [role="status"]')].map((p) => p.textContent.trim()).join(' | ')`);
          const engineReads = (): Promise<number> => journey('requests.filter((r) => r === "list_engines").length');
          const loading = (): Promise<boolean> => execute(`return !!document.querySelector('main.guide')?.textContent.includes('Comprobando motores')`);
          const useButtons = (): Promise<number> => execute(`return [...document.querySelectorAll('main.guide button')].filter((b) => b.textContent.trim() === 'Usar esta IA').length`);
          const picker = (): Promise<boolean> => execute(`return !!document.querySelector('#guide-ollama-model')`);
          const saved = (): Promise<string[]> => journey('requests.filter((r) => r === "update_bot" || r === "create_bot")');
          const fitsWidth = (): Promise<boolean> => execute(`return document.documentElement.scrollWidth <= innerWidth
            && [...document.querySelectorAll('main.guide p, main.guide button, main.guide select, main.guide code')].every((el) =>
              el.getBoundingClientRect().right <= innerWidth + 1 && (el.tagName === 'CODE' || el.scrollWidth <= el.clientWidth + 1))`);
          const visibleOn = (step: string, seen: Seen, label: string, ring = true) => {
            assert.equal(seen.text, label, `${step}: el foco está en ${seen.at} («${seen.text}»)`);
            assert.ok(seen.inView && !seen.covered, `${step}: «${label}» fuera de la ventana (${seen.inView}) o tapado (${seen.covered})`);
            if (ring) assert.ok(seen.ring, `${step}: «${label}» sin indicador de foco`);
          };
          const MISSING = 'Ollama está disponible, pero tu asistente necesita un modelo. Descarga uno en una terminal, por ejemplo con ollama pull <modelo>';
          /** Sin modelo: Ollama no se puede elegir ni se ofrece seguir, y la tarjeta dice qué falta. */
          const stillMissing = async (step: string) => {
            const shown = await guideText();
            for (const text of ['Necesitan un paso', 'Ollama', 'Falta un modelo', MISSING, 'Después pulsa «Volver a comprobar».']) {
              assert.ok(shown.includes(text), `${step}: falta «${text}»: «${shown}»`);
            }
            assert.ok(!shown.includes('Listas para usar'), `${step}: Ollama sin modelo se da por lista: «${shown}»`);
            assert.equal(await execute(`return document.querySelector('#guide-title')?.textContent.trim()`), '¿Con qué IA quieres trabajar?',
              `${step}: sin modelo, la guía pasa del primer paso`);
            assert.equal(await useButtons(), 0, `${step}: sin modelo se ofrece «Usar esta IA»`);
            assert.equal(await picker(), false, `${step}: sin modelo se ofrece elegir uno`);
            assert.deepEqual(await saved(), [], `${step}: sin modelo se guarda a Coordi`);
            assert.equal(await fitsWidth(), true, `${step}: la guía sin modelo no cabe a lo ancho`);
          };
          /** Intro en «Volver a comprobar»: espera la lectura nueva y su aviso. */
          const recheck = async (status: string) => {
            const before = await engineReads();
            await keys(enter);
            await waitUntil(async () => (await engineReads()) > before && !(await loading()) || null, driver, guideText);
            const shown = await soon(statusText, (v) => v.includes(status));
            await settle();
            assert.ok(shown.includes(status), `tras volver a comprobar, el aviso no dice «${status}»: «${shown}»`);
          };

          assert.equal(await execute('return innerWidth'), width);
          await waitUntil(async () => (await guideText()).includes('Falta un modelo') && !(await loading()) || null, driver, guideText);
          await settle();
          const initial = await note('inicio');
          assert.ok(initial.at.startsWith('h1#guide-title'), `al abrir, el foco queda en ${initial.at} («${initial.text}»)`);
          assert.equal(initial.text, '¿Con qué IA quieres trabajar?');
          await stillMissing('inicio');
          await capture('sin-modelo');

          // Tab llega a «Volver a comprobar»; Intro sin modelo descargado: nada cambia, el aviso dice
          // que sigue faltando y el foco se queda en el botón.
          await keys(TAB);
          visibleOn('tab-1', await note('tab-1'), 'Volver a comprobar');
          await recheck('Comprobación terminada. Ollama sigue sin modelos: descarga uno con «ollama pull» y vuelve a comprobar.');
          visibleOn('reintento-sin-modelo', await note('reintento-sin-modelo'), 'Volver a comprobar');
          await stillMissing('reintento-sin-modelo');
          await capture('reintento-sin-modelo');
          // Tab sigue y Mayús+Tab vuelve al botón con el indicador visible.
          await keys(TAB);
          assert.notEqual((await note('tab-tras-reintento')).at, 'body', 'Tab tras volver a comprobar pierde el foco');
          await shiftTab();
          visibleOn('mayus-tab', await note('mayus-tab'), 'Volver a comprobar');

          // La persona descarga un modelo en una terminal; Intro otra vez y Ollama pasa a estar lista,
          // pero hay que elegir el modelo de forma explícita antes de seguir.
          await journey('pullModel()');
          await recheck('Ollama ya se puede elegir.');
          visibleOn('tras-descargar', await note('tras-descargar'), 'Volver a comprobar');
          const ready = await guideText();
          for (const text of ['Listas para usar', 'Lista', 'Propuesta', 'Modelo para tu asistente']) {
            assert.ok(ready.includes(text), `tras descargar el modelo falta «${text}»: «${ready}»`);
          }
          assert.ok(!ready.includes('Falta un modelo') && !ready.includes('Necesitan un paso'), `tras descargar el modelo sigue pendiente: «${ready}»`);
          assert.equal(await useButtons(), 0, 'sin elegir el modelo ya se ofrece «Usar esta IA»');
          assert.equal(await fitsWidth(), true, 'la guía con el modelo descargado no cabe a lo ancho');
          await capture('con-modelo');

          // Tab llega a la lista de modelos; Flecha abajo elige el descargado y aparece «Usar esta IA».
          await keys(TAB);
          const models = await note('tab-modelo');
          assert.ok(models.at.startsWith('select#guide-ollama-model'), `Tab desde «Volver a comprobar» llega a ${models.at} («${models.text}»)`);
          assert.ok(models.inView && !models.covered && models.ring, 'la lista de modelos sin foco visible, fuera de la ventana o tapada');
          await keys('');
          await waitUntil(async () => (await useButtons()) === 1 || null, driver, guideText);
          assert.equal(await execute('return document.activeElement.id === "guide-ollama-model" && document.activeElement.value'), 'qwen3:8b',
            'Flecha abajo no elige el modelo o saca el foco de la lista');
          await keys(TAB);
          visibleOn('tab-usar', await note('tab-usar'), 'Usar esta IA');

          // Paso 1 → 2 → 3 con Intro; el modelo elegido se ve en los dos pasos.
          await keys(enter);
          await waitUntil(async () => (await guideText()).includes('Prepara el acceso') || null, driver, guideText);
          await settle();
          visibleOn('paso-acceso', await note('paso-acceso'), 'Prepara el acceso', false);
          assert.ok((await guideText()).includes('Modelo: Qwen 3 8B'), 'el paso de acceso no muestra el modelo elegido');
          await capture('acceso');
          await keys(TAB);
          visibleOn('tab-siguiente', await note('tab-siguiente'), 'Siguiente');
          await keys(enter);
          await waitUntil(async () => (await guideText()).includes('Forma de la mascota') || null, driver, guideText);
          await settle();
          visibleOn('paso-coordi', await note('paso-coordi'), 'Ponle nombre a tu asistente', false);
          assert.ok((await guideText()).includes('Modelo: Qwen 3 8B'), 'el último paso no muestra el modelo elegido');
          // Primero, su nombre; luego, «Sorpréndeme», cuatro ideas y «Otras ideas».
          await keys(TAB);
          assert.equal(await execute(`return document.activeElement.id`), 'guide-name', 'Tab desde el título no llega al nombre');
          await keys('Coordi');
          for (let i = 0; i < 7; i++) await keys(TAB);
          const mascot = await note('tab-mascota');
          // La forma se elige con un grupo de opciones: una sola parada de Tab y flechas dentro.
          assert.equal(await execute(`return document.activeElement.matches('#guide-mascot input[type=radio]:checked')`), true,
            `Tab desde las ideas llega a ${mascot.at} («${mascot.text}»)`);
          await keys(TAB);
          visibleOn('tab-abrir', await note('tab-abrir'), 'Abrir el chat');
          assert.equal(await fitsWidth(), true, 'el último paso no cabe a lo ancho');
          await capture('coordi');
          assert.deepEqual(await saved(), [], 'la guía guarda antes de «Abrir el chat»');

          // Intro abre el chat con Coordi en Ollama y el modelo elegido, con el foco en el campo.
          await keys(enter);
          await waitUntil(async () => execute('return !!document.querySelector("#msg") && document.querySelector("main.guide") === null') || null, driver, text);
          await waitUntil(async () => (await text()).includes('Prueba tu primer encargo') || null, driver, text);
          await settle();
          const chat = await note('chat');
          await capture('chat');
          assert.ok(chat.at.startsWith('textarea#msg') || chat.at.startsWith('input#msg'), `tras «Abrir el chat», el foco queda en ${chat.at} («${chat.text}»)`);
          assert.ok(chat.inView && !chat.covered, 'tras «Abrir el chat», el campo del chat no se ve o está tapado');
          assert.equal(await execute('return document.activeElement.value'), '', 'tras «Abrir el chat», el campo trae texto');
          assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'ollama' }], 'Coordi no queda con Ollama');
          assert.equal(await journey('coordiModel'), 'qwen3:8b', 'Coordi no queda con el modelo descargado');
          assert.deepEqual(await saved(), ['update_bot'], 'la guía no guarda una sola vez');
          assert.deepEqual(await journey('sent'), [], 'completar la guía envía mensajes');
          return;
        }
        if (scenario === 'clave-reintento' || scenario === 'clave-otro-motor') {
          // OpenAI pide clave y Claude Code está lista. El llavero falla al guardar la clave; la
          // persona reintenta (o elige otra IA) solo con Tab, Mayús+Tab, Intro y escribiendo.
          const retry = scenario === 'clave-reintento';
          const evidence: Record<string, unknown> = {};
          type Seen = Focus & { covered: boolean };
          const note = async (step: string): Promise<Seen> => {
            const covered = await execute(`
              const el = document.activeElement;
              if (el === document.body) return true;
              const r = el.getBoundingClientRect();
              const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
              return !hit || !(el === hit || el.contains(hit));`);
            evidence[step] = { ...(await where()), covered };
            if (captures) {
              await mkdir(captures, { recursive: true });
              await writeFile(path.join(captures, `${scenario}-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            }
            return evidence[step] as Seen;
          };
          const guideText = (): Promise<string> => execute(`return document.querySelector('main.guide')?.innerText.replace(/\\s+/g, ' ').trim() ?? ''`);
          const alerts = (): Promise<string> => execute(`return [...document.querySelectorAll('main.guide [role="alert"]')].map((p) => p.textContent.trim()).join(' | ')`);
          const title = (): Promise<string> => execute(`return document.querySelector('#guide-title')?.textContent.trim() ?? ''`);
          const saves = (): Promise<{ engine: string; attempt: string }[]> => journey('keySaves');
          const saved = (): Promise<string[]> => journey('requests.filter((r) => r === "update_bot" || r === "create_bot")');
          const fitsWidth = (): Promise<boolean> => execute(`return document.documentElement.scrollWidth <= innerWidth
            && [...document.querySelectorAll('main.guide p, main.guide button, main.guide input, main.guide select')].every((el) =>
              el.getBoundingClientRect().right <= innerWidth + 1 && el.scrollWidth <= el.clientWidth + 1)`);
          const visibleOn = (step: string, seen: Seen, label: string, ring = true) => {
            assert.equal(seen.text, label, `${step}: el foco está en ${seen.at} («${seen.text}»)`);
            assert.ok(seen.inView && !seen.covered, `${step}: «${label}» fuera de la ventana (${seen.inView}) o tapado (${seen.covered})`);
            if (ring) assert.ok(seen.ring, `${step}: «${label}» sin indicador de foco`);
          };
          /** Tab hasta el control con ese texto o nombre accesible (sin saltar al pie de la guía). */
          const tabToLabel = async (label: string) => {
            for (let i = 0; i < 30; i++) {
              await keys(TAB);
              const seen = await where();
              if (seen.text === label) return;
              assert.notEqual(seen.text, 'Saltar', `Tab llega a «Saltar» sin pasar por «${label}»`);
            }
            assert.fail(`Tab no alcanza «${label}»`);
          };
          const FIELD = 'Clave de API del proveedor para OpenAI';
          // Valor ficticio: lo escribe la persona y no debe quedar en ningún almacén de la ventana.
          const TYPED = 'clave-ficticia-de-prueba';
          /** Tras un fallo: el aviso orienta, el foco vuelve al campo con lo escrito y se ve entero. */
          const afterFailure = async (step: string, expected: string) => {
            const told = await waitUntil(async () => (await alerts()) || null, driver, guideText);
            await settle();
            assert.ok(told.includes(expected), `${step}: el aviso dice «${told}»`);
            assert.equal(await title(), 'Prepara el acceso', `${step}: tras el fallo, la guía sale del paso de la clave`);
            const seen = await note(step);
            visibleOn(step, seen, FIELD, false);
            assert.equal(await execute('return document.activeElement.value'), TYPED, `${step}: tras el fallo, el campo pierde lo escrito`);
            assert.equal(await execute(`return [...document.querySelectorAll('main.guide button')].some((b) => b.textContent.trim() === 'Guardar de nuevo' && !b.disabled)`),
              true, `${step}: tras el fallo no se ofrece «Guardar de nuevo»`);
            assert.equal(await fitsWidth(), true, `${step}: el aviso o el formulario no caben a lo ancho`);
            assert.deepEqual(await saved(), [], `${step}: tras el fallo se guarda a Coordi`);
          };

          assert.equal(await execute('return innerWidth'), width);
          await waitUntil(async () => (await guideText()).includes('Falta una clave') || null, driver, guideText);
          await settle();
          const initial = await note('inicio');
          assert.ok(initial.at.startsWith('h1#guide-title'), `al abrir, el foco queda en ${initial.at} («${initial.text}»)`);
          await capture('inicio');

          // Paso 1 → 2: Tab hasta «Añadir clave» de OpenAI; Intro lleva al título del paso de acceso.
          await tabToLabel('Añadir clave');
          visibleOn('tab-anadir-clave', await note('tab-anadir-clave'), 'Añadir clave');
          await keys(enter);
          await waitUntil(async () => (await guideText()).includes('Guarda la clave de OpenAI en el llavero') || null, driver, guideText);
          await settle();
          visibleOn('paso-clave', await note('paso-clave'), 'Prepara el acceso', false);
          await keys(TAB);
          visibleOn('tab-campo', await note('tab-campo'), FIELD);
          await keys(TYPED);

          // Intro guarda; el llavero está bloqueado.
          await journey(retry ? 'failKey("locked", "timeout")' : 'failKey("no_provider")');
          await keys(enter);
          await waitUntil(async () => (await saves()).length === 1 || null, driver, guideText);
          await afterFailure('fallo-1', retry ? 'El llavero está bloqueado.' : 'No hay un proveedor de Secret Service disponible.');
          await capture('fallo');

          if (retry) {
            // Intro desde el campo otra vez: el llavero no responde a tiempo.
            await keys(enter);
            await waitUntil(async () => (await saves()).length === 2 || null, driver, guideText);
            await afterFailure('fallo-2', 'El llavero no respondió a tiempo.');
            const shown = await alerts();
            assert.ok(!shown.includes('El llavero está bloqueado'), `el aviso anterior sigue a la vista: «${shown}»`);
            // Tab llega a «Guardar de nuevo» y Mayús+Tab vuelve al campo.
            await keys(TAB);
            visibleOn('tab-guardar', await note('tab-guardar'), 'Guardar de nuevo');
            await shiftTab();
            visibleOn('mayus-tab', await note('mayus-tab'), FIELD);
            // Ya desbloqueado, Intro guarda y la guía pasa a preparar a Coordi.
            await keys(enter);
            await waitUntil(async () => (await guideText()).includes('Forma de la mascota') || null, driver, guideText);
            await settle();
            visibleOn('paso-coordi', await note('paso-coordi'), 'Ponle nombre a tu asistente', false);
            assert.equal(await alerts(), '', 'tras guardar la clave sigue un aviso de error');
            const attempts = await saves();
            assert.equal(attempts.length, 3, 'la clave no se guarda tres veces');
            assert.equal(new Set(attempts.map(({ attempt }) => attempt)).size, 3, 'un reintento reutiliza el intento anterior');
          } else {
            // Tab pasa por «Guardar de nuevo» y llega a «Elegir otra IA»; Intro vuelve al paso 1.
            await tabToLabel('Elegir otra IA');
            visibleOn('tab-otra-ia', await note('tab-otra-ia'), 'Elegir otra IA');
            await keys(enter);
            await waitUntil(async () => (await title()) === '¿Con qué IA quieres trabajar?' || null, driver, title);
            await settle();
            visibleOn('paso-elegir', await note('paso-elegir'), '¿Con qué IA quieres trabajar?', false);
            assert.equal(await alerts(), '', 'al elegir otra IA sigue el aviso del llavero');
            const choice = await guideText();
            assert.ok(choice.includes('Falta una clave'), `al volver, OpenAI se da por lista: «${choice}»`);
            assert.equal(await execute(`return !!document.querySelector('#guide-key')`), false, 'al volver sigue el campo de la clave');
            // Claude Code: «Usar esta IA», «Siguiente» y la guía pasa a preparar a Coordi.
            await tabToLabel('Usar esta IA');
            visibleOn('tab-usar', await note('tab-usar'), 'Usar esta IA');
            await keys(enter);
            await waitUntil(async () => (await guideText()).includes('Claude Code ya tiene acceso.') || null, driver, guideText);
            await settle();
            visibleOn('paso-acceso', await note('paso-acceso'), 'Prepara el acceso', false);
            await keys(TAB);
            visibleOn('tab-siguiente', await note('tab-siguiente'), 'Siguiente');
            await keys(enter);
            await waitUntil(async () => (await guideText()).includes('Forma de la mascota') || null, driver, guideText);
            await settle();
            visibleOn('paso-coordi', await note('paso-coordi'), 'Ponle nombre a tu asistente', false);
            assert.equal((await saves()).length, 1, 'elegir otra IA vuelve a guardar la clave');
          }

          // Paso 3: Tab pasa por el nombre y la mascota y llega a «Abrir el chat»; Intro abre el chat.
          // Primero, su nombre; luego, «Sorpréndeme», cuatro ideas y «Otras ideas».
          await keys(TAB);
          assert.equal(await execute(`return document.activeElement.id`), 'guide-name', 'Tab desde el título no llega al nombre');
          await keys('Coordi');
          for (let i = 0; i < 7; i++) await keys(TAB);
          const mascot = await note('tab-mascota');
          // La forma se elige con un grupo de opciones: una sola parada de Tab y flechas dentro.
          assert.equal(await execute(`return document.activeElement.matches('#guide-mascot input[type=radio]:checked')`), true,
            `Tab desde las ideas llega a ${mascot.at} («${mascot.text}»)`);
          await keys(TAB);
          visibleOn('tab-abrir', await note('tab-abrir'), 'Abrir el chat');
          assert.equal(await fitsWidth(), true, 'el último paso no cabe a lo ancho');
          await capture('coordi');
          assert.deepEqual(await saved(), [], 'la guía guarda antes de «Abrir el chat»');
          await keys(enter);
          await waitUntil(async () => execute('return !!document.querySelector("#msg") && document.querySelector("main.guide") === null') || null, driver, text);
          await waitUntil(async () => (await text()).includes('Prueba tu primer encargo') || null, driver, text);
          await settle();
          const chat = await note('chat');
          await capture('chat');
          assert.ok(chat.at.startsWith('textarea#msg') || chat.at.startsWith('input#msg'), `tras «Abrir el chat», el foco queda en ${chat.at} («${chat.text}»)`);
          assert.ok(chat.inView && !chat.covered, 'tras «Abrir el chat», el campo del chat no se ve o está tapado');
          assert.equal(await execute('return document.activeElement.value'), '', 'tras «Abrir el chat», el campo trae texto');
          assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: retry ? 'openai' : 'claude' }], 'Coordi no queda con la IA elegida');
          assert.deepEqual(await saved(), ['update_bot'], 'la guía no guarda una sola vez');
          assert.deepEqual(await journey('sent'), [], 'completar la guía envía mensajes');
          // Lo escrito no queda en la ventana ni el intento pendiente en el perfil.
          assert.equal(await execute(`const all = [localStorage, sessionStorage].flatMap((s) => Object.keys(s).map((k) => k + '=' + s.getItem(k)));
            return all.some((e) => e.includes(arguments[0]) || e.includes('guide-key-attempt'))`, [TYPED]), false,
          'la clave o su intento quedan guardados en la ventana');
          return;
        }
        if (scenario === 'alta-corte') {
          // Guía en el paso del equipo. Solo Tab, Mayús+Tab e Intro, sin clics ni focus(). El daemon
          // ficticio guarda el alta y la conexión cae antes de la respuesta; después se recarga la
          // página con el mismo daemon (`reabrir=1`), como al cerrar y reabrir la app.
          const evidence: Record<string, unknown> = {};
          type Seen = Focus & { covered: boolean };
          /** Dónde está el foco y si otro elemento tapa su centro. */
          const note = async (step: string): Promise<Seen> => {
            const covered = await execute(`
              const el = document.activeElement;
              if (el === document.body) return true;
              const r = el.getBoundingClientRect();
              const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
              return !hit || !(el === hit || el.contains(hit));`);
            evidence[step] = { ...(await where()), covered };
            if (captures) {
              await mkdir(captures, { recursive: true });
              await writeFile(path.join(captures, `alta-corte-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            }
            return evidence[step] as Seen;
          };
          const visibleOn = (step: string, seen: Seen, label: string, ring = true) => {
            assert.equal(seen.text, label, `${step}: el foco está en ${seen.at} («${seen.text}»)`);
            assert.ok(seen.inView && !seen.covered, `${step}: «${label}» fuera de la ventana (${seen.inView}) o tapado (${seen.covered})`);
            if (ring) assert.ok(seen.ring, `${step}: «${label}» sin indicador de foco`);
          };
          /** Tab (o Mayús+Tab) hasta el control que cumple `probe` (sobre `el`, el enfocado). */
          const tabUntil = async (probe: string, label: string, back = false) => {
            for (let i = 0; i < 60; i++) {
              if (back) await shiftTab();
              else await keys(TAB);
              if (await execute(`const el = document.activeElement; return !!(${probe});`)) return;
            }
            assert.fail(`${back ? 'Mayús+Tab' : 'Tab'} no alcanza ${label}`);
          };
          /** Sin desplazamiento lateral: ni la página, ni la vista, ni sus textos y botones. */
          const fitsWidth = (): Promise<boolean> => execute(`
            const main = document.querySelector('.main-content');
            return document.documentElement.scrollWidth <= innerWidth && main.scrollWidth <= main.clientWidth + 1
              && [...main.querySelectorAll('p, button, h1, h2, h3')].filter((el) => el.checkVisibility())
                .every((el) => el.getBoundingClientRect().right <= innerWidth + 1 && el.scrollWidth <= el.clientWidth + 1)`);
          const creations = (): Promise<string[]> => journey('requests.filter((r) => r === "create_bot")');
          const addRedactor = `el.textContent.trim() === 'Añadir Redactor al equipo'`;
          const redactorRow = `el.matches('.item.bot') && el.querySelector('.name')?.textContent.trim() === 'Redactor'`;

          assert.equal(await execute('return innerWidth'), width);
          const proposal = '.card:has([data-proposal="writer"])';
          await waitUntil(() => execute(`const card = document.querySelector(arguments[0]);
            return !!card?.innerText.includes('IA sugerida: Claude Code') && !!card.querySelector('button.primary:enabled')`, [proposal]), driver, text);
          await settle();
          const initial = await note('inicio');
          assert.ok(initial.at.startsWith('h1#team-guide-title'), `al abrir, el foco queda en ${initial.at} («${initial.text}»)`);
          assert.equal(await fitsWidth(), true, 'la guía del equipo no cabe a lo ancho');
          await capture('propuesta');

          // Tab hasta «Añadir Redactor al equipo»; Intro con la conexión a punto de caer.
          await tabUntil(addRedactor, '«Añadir Redactor al equipo»');
          visibleOn('tab-anadir', await note('tab-anadir'), 'Añadir Redactor al equipo');
          await journey('cutOnCreate()');
          await keys(enter);
          await waitUntil(async () => (await text()).includes('Sin conexión. Volveremos a comprobar el equipo al reconectar.') || null, driver, text);
          await settle();
          await note('corte');
          await capture('corte');
          assert.equal(await journey('down'), true, 'la conexión no llegó a cortarse');
          assert.deepEqual(await creations(), ['create_bot'], 'durante el corte, el alta no se pidió una sola vez');
          assert.ok(!(await text()).includes('Ya está en tu equipo'), 'sin respuesta, la guía da el alta por confirmada');
          assert.equal(await execute(`return [...document.querySelectorAll('main button')]
            .filter((b) => b.textContent.trim().startsWith('Añadir') && !b.disabled).length`), 0, 'sin conexión se puede pedir otra alta');
          assert.equal(await fitsWidth(), true, 'sin conexión, la guía del equipo no cabe a lo ancho');

          // Al reconectar, la lectura encuentra a Redactor: lo da por añadido y el foco va a «Continuar al chat».
          assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
          await waitUntil(async () => (await text()).includes('La respuesta se perdió, pero Redactor ya está en tu equipo. Puedes continuar al chat.') || null, driver, text);
          await settle();
          const resumed = await note('reconectado');
          await capture('retomada');
          visibleOn('reconectado', resumed, 'Continuar al chat');
          assert.deepEqual(await creations(), ['create_bot'], 'al reconectar se repite el alta');
          assert.deepEqual(await journey('team.map(({ name }) => name)'), ['Coordi', 'Redactor']);
          assert.equal(await execute(`return document.querySelectorAll('[data-bot="bot-redactor"]').length`), 1, 'Redactor aparece más de una vez');
          assert.ok((await text()).includes('Redactor · Ya está en tu equipo'), 'la ficha de Redactor no dice que ya está en el equipo');
          assert.equal(await fitsWidth(), true, 'tras retomar el alta, la guía no cabe a lo ancho');

          // Tab sigue adelante y Mayús+Tab vuelve a «Continuar al chat» con el indicador visible.
          await keys(TAB);
          const next = await note('tab-tras-retomar');
          assert.notEqual(next.at, 'body', 'Tab desde «Continuar al chat» pierde el foco');
          await shiftTab();
          visibleOn('mayus-tab', await note('mayus-tab'), 'Continuar al chat');

          // Intro abre el chat con Coordi, con el foco en el campo de mensaje y sin enviar nada.
          await keys(enter);
          await waitUntil(async () => (await text()).includes('puedo repartir el trabajo con el equipo') || null, driver, text);
          await settle();
          const chat = await soon(note.bind(null, 'chat'), (v) => v.at.startsWith('textarea#msg'));
          await capture('chat');
          // El foco lo pone la app al abrir el chat: se exige el destino, no el anillo.
          assert.ok(chat.at.startsWith('textarea#msg') || chat.at.startsWith('input#msg'), `tras «Continuar al chat», el foco queda en ${chat.at} («${chat.text}»)`);
          assert.ok(chat.inView && !chat.covered, 'tras «Continuar al chat», el campo del chat no se ve o está tapado');
          assert.equal(await execute('return document.activeElement.value'), '', 'tras «Continuar al chat», el campo trae texto');

          // Reabrir la app: misma página recargada, el daemon conserva a Redactor y la app su perfil.
          await command('POST', '/refresh', {});
          await waitUntil(() => execute('return document.documentElement.dataset.galleryReady === "true" || null'), driver, text);
          await waitUntil(async () => (await text()).includes('puedo repartir el trabajo con el equipo') || null, driver, text);
          await waitUntil(() => execute(`return [...document.querySelectorAll('.item.bot .name')].some((n) => n.textContent.trim() === 'Redactor') || null`), driver, text);
          await settle();
          await note('reapertura');
          await capture('reapertura');
          assert.equal(await execute('return !document.querySelector("main.guide, #team-guide-title, #guide-title")'), true, 'al reabrir vuelve la bienvenida');
          assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'claude' }, { name: 'Redactor', engine: 'claude' }], 'al reabrir cambia el equipo');
          assert.deepEqual(await creations(), [], 'al reabrir se pide otra alta');
          assert.equal(await fitsWidth(), true, 'al reabrir, el chat no cabe a lo ancho');

          // El lateral muestra a Coordi y a Redactor; a 480 px, detrás de «Menú».
          if (width === 480) {
            await tabUntil(`el.matches('button.nav-toggle')`, '«Menú»');
            visibleOn('tab-menu', await note('tab-menu'), 'Menú');
            await keys(enter);
            await settle();
          }
          await tabUntil(redactorRow, 'Redactor en el lateral');
          const row = await note('tab-redactor');
          await capture('lateral');
          assert.ok(row.text.startsWith('Redactor'), `Tab llega a ${row.at} («${row.text}»)`);
          assert.ok(row.inView && !row.covered && row.ring, `Redactor en el lateral fuera de la ventana (${row.inView}), tapado (${row.covered}) o sin indicador (${row.ring})`);
          const side = await execute(`
            const column = document.querySelector('nav.column');
            const names = [...column.querySelectorAll('.item.bot')].map((b) => b.querySelector('.name').textContent.trim());
            const cut = [...column.querySelectorAll('.item.bot, .item.bot .name, .item.bot .meta')]
              .some((el) => el.getBoundingClientRect().right > innerWidth + 1 || el.getBoundingClientRect().left < -1);
            return { names, cut, overflow: column.scrollWidth > column.clientWidth + 1 || document.documentElement.scrollWidth > innerWidth };`);
          assert.deepEqual(side, { names: ['Coordi', 'Redactor'], cut: false, overflow: false }, 'el lateral tras reabrir');
          await shiftTab();
          const coordiRow = await note('mayus-tab-coordi');
          assert.ok(coordiRow.text.startsWith('Coordi') && coordiRow.inView && !coordiRow.covered && coordiRow.ring,
            `Mayús+Tab desde Redactor llega a ${coordiRow.at} («${coordiRow.text}»)`);
          await keys(TAB);

          // Intro abre el chat de Redactor; Tab llega a su campo de mensaje, listo para escribir.
          await keys(enter);
          await waitUntil(() => execute(`return [...document.querySelectorAll('.item.bot[aria-current="page"] .name')]
            .some((n) => n.textContent.trim() === 'Redactor') && !!document.querySelector('#msg') || null`), driver, text);
          await settle();
          await note('chat-redactor');
          await tabUntil(`el.id === 'msg'`, 'el campo de mensaje');
          const composer = await note('tab-mensaje');
          await capture('chat-redactor');
          assert.ok(composer.inView && !composer.covered, `el campo de mensaje fuera de la ventana (${composer.inView}) o tapado (${composer.covered})`);
          // El campo no lleva contorno: el foco se marca con el borde del compositor en `--cyan`.
          assert.equal(await execute(`
            const el = document.activeElement;
            const box = el.closest('.composer');
            const probe = document.createElement('span');
            probe.style.color = 'var(--cyan)';
            box.append(probe);
            const cyan = getComputedStyle(probe).color;
            probe.remove();
            return el.matches(':focus-visible') && getComputedStyle(box).borderTopColor === cyan;`), true,
          'el campo de mensaje alcanzado con Tab no marca el foco en el compositor');
          assert.equal(await execute('return document.activeElement.value'), '', 'el campo del chat de Redactor trae texto');
          assert.equal(await fitsWidth(), true, 'el chat de Redactor no cabe a lo ancho');
          assert.deepEqual(await creations(), [], 'abrir el chat de Redactor pide otra alta');
          assert.deepEqual(await journey('sent'), [], 'el recorrido envía mensajes');
          return;
        }
        if (scenario.startsWith('turno-fallo')) {
          // Bienvenida con Claude Code lista y chat con Coordi. Solo Tab, Mayús+Tab e Intro, sin
          // clics ni focus(). El daemon ficticio hace fallar el primer turno de Coordi (`failTurn`)
          // y responde al reintentarlo. Cada modo, en una carga nueva desde la bienvenida.
          const modes = scenario === 'turno-fallo-corte' ? ['corte'] as const : ['motor', 'parcial'] as const;
          const ANSWER = 'Aquí tienes la reunión de ayer en tres puntos';
          const FAILED = 'Claude Code no respondió a tiempo';
          const DRAFT = 'Y añade quién vino';
          const ANNOUNCED = `El turno de Coordi terminó sin respuesta: ${FAILED}. Pulsa «Reintentar» para volver a intentarlo.`;
          const evidence: Record<string, unknown> = {};
          type Seen = Focus & { covered: boolean };
          /** Dónde está el foco y si otro elemento tapa su centro. */
          const note = async (step: string): Promise<Seen> => {
            const covered = await execute(`
              const el = document.activeElement;
              if (el === document.body) return true;
              const r = el.getBoundingClientRect();
              const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
              return !hit || !(el === hit || el.contains(hit));`);
            evidence[step] = { ...(await where()), covered };
            if (captures) {
              await mkdir(captures, { recursive: true });
              await writeFile(path.join(captures, `${scenario}-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            }
            return evidence[step] as Seen;
          };
          /** Tab (o Mayús+Tab) hasta el control que cumple `probe` (sobre `el`, el enfocado). */
          const tabUntil = async (probe: string, label: string, back = false) => {
            for (let i = 0; i < 60; i++) {
              if (back) await shiftTab();
              else await keys(TAB);
              if (await execute(`const el = document.activeElement; return !!(${probe});`)) return;
            }
            assert.fail(`${back ? 'Mayús+Tab' : 'Tab'} no alcanza ${label}`);
          };
          const visibleOn = (step: string, seen: Seen, label: string, ring = true) => {
            assert.equal(seen.text, label, `${step}: el foco está en ${seen.at} («${seen.text}»)`);
            assert.ok(seen.inView && !seen.covered, `${step}: «${label}» fuera de la ventana (${seen.inView}) o tapado (${seen.covered})`);
            if (ring) assert.ok(seen.ring, `${step}: «${label}» sin indicador de foco`);
          };
          const guideText = (): Promise<string> => execute(`return document.querySelector('main.guide')?.innerText.replace(/\\s+/g, ' ').trim() ?? ''`);
          /** Sin desplazamiento lateral: ni la página, ni la vista, ni sus textos y botones. */
          const fitsWidth = (): Promise<boolean> => execute(`
            const main = document.querySelector('.main-content');
            return document.documentElement.scrollWidth <= innerWidth && main.scrollWidth <= main.clientWidth + 1
              && [...main.querySelectorAll('p, button, h1, h2, h3, .bubble, .system-msg')].filter((el) => el.checkVisibility())
                .every((el) => el.getBoundingClientRect().right <= innerWidth + 1 && el.scrollWidth <= el.clientWidth + 1)`);
          /** Lo que se ve del chat: el encargo, los «Reintentar», la respuesta y lo que sigue a medias. */
          const chatState = (): Promise<{ requests: number; pending: number; retry: { text: string; disabled: boolean; aria: string | null }[];
            answers: number; failures: string[]; streaming: number; announced: string; live: boolean }> => execute(`
            const main = document.querySelector('.main-content');
            const shown = (el) => el.checkVisibility();
            const region = document.querySelector('[data-turn-failure]');
            return {
              requests: [...main.querySelectorAll('.user-msg')].filter((r) => r.textContent.includes(arguments[0])).length,
              pending: main.querySelectorAll('.user-msg.pending').length,
              retry: [...main.querySelectorAll('button.retry')].filter(shown)
                .map((b) => ({ text: b.textContent.trim(), disabled: b.disabled, aria: b.getAttribute('aria-disabled') })),
              answers: main.innerText.split(arguments[1]).length - 1,
              failures: [...main.querySelectorAll('.bubble.bot .err, .system-msg')].filter(shown)
                .map((el) => el.innerText.replace(/\\s+/g, ' ').trim()),
              streaming: main.querySelectorAll('.bubble.bot.streaming').length,
              announced: region?.textContent.replace(/\\s+/g, ' ').trim() ?? '',
              live: region?.getAttribute('role') === 'status' && region.getAttribute('aria-live') === 'polite',
            };`, [REQUEST, ANSWER]);

          for (const mode of modes) {
            // Perfil limpio: ni el borrador ni la guía de la carga anterior. Se borra desde una
            // página del mismo origen sin la app, que podría volver a guardar el borrador.
            await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/first-hour-audit.md` });
            await execute('localStorage.clear(); sessionStorage.clear(); return true');
            await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/journey-gallery.html?start=guide` });
            assert.equal(await execute('return innerWidth'), width);
            // Bienvenida con teclado: «Usar esta IA», «Siguiente» y «Abrir el chat».
            await waitUntil(() => execute(`return [...document.querySelectorAll('main.guide button')]
              .some((b) => b.textContent.trim() === 'Usar esta IA') || null`), driver, guideText);
            await settle();
            await tabUntil(`el.textContent.trim() === 'Usar esta IA'`, '«Usar esta IA»');
            visibleOn(`${mode}-usar`, await note(`${mode}-usar`), 'Usar esta IA');
            await keys(enter);
            await waitUntil(async () => (await guideText()).includes('Claude Code ya tiene acceso.') || null, driver, guideText);
            await settle();
            await tabUntil(`el.textContent.trim() === 'Siguiente'`, '«Siguiente»');
            await keys(enter);
            await waitUntil(async () => (await guideText()).includes('Forma de la mascota') || null, driver, guideText);
            await settle();
            await tabUntil(`el.id === 'guide-name'`, 'el nombre');
            await keys('Coordi');
            await tabUntil(`el.textContent.trim() === 'Abrir el chat'`, '«Abrir el chat»');
            visibleOn(`${mode}-abrir`, await note(`${mode}-abrir`), 'Abrir el chat');
            await keys(enter);
            await waitUntil(async () => execute('return !!document.querySelector("#msg") && document.querySelector("main.guide") === null') || null, driver, text);
            await waitUntil(async () => (await text()).includes('Prueba tu primer encargo') || null, driver, text);
            await settle();
            const chat = await note(`${mode}-chat`);
            assert.ok(chat.at.startsWith('textarea#msg'), `${mode}: tras «Abrir el chat», el foco queda en ${chat.at} («${chat.text}»)`);
            assert.equal(await execute('return document.activeElement.value'), '', `${mode}: tras «Abrir el chat», el campo trae texto`);
            assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'claude' }], `${mode}: Coordi no queda con Claude Code`);

            // Primer encargo con Intro; el turno de Coordi va a fallar.
            await journey(`failTurn("${mode}")`);
            await keys(REQUEST);
            await keys(enter);
            if (mode === 'corte') {
              // El socket cae a mitad del turno, que falla durante el corte: no llega ningún evento.
              await waitUntil(async () => (await journey('down')) || null, driver, text);
              await settle();
              const cut = await chatState();
              assert.equal(cut.streaming, 0, 'corte: sin conexión, la respuesta sigue «pensando»');
              assert.deepEqual(cut.retry, [], 'corte: sin conexión ya se ofrece «Reintentar»');
              assert.equal(cut.requests, 1, `corte: durante el corte, el encargo se ve ${cut.requests} veces`);
              await capture('corte');
              // Con la conexión caída, la persona sigue escribiendo: el foco no se ha ido del campo.
              const during = await note('corte-campo');
              assert.ok(during.at.startsWith('textarea#msg') && during.inView && !during.covered,
                `corte: durante el corte, el foco queda en ${during.at} (en la ventana ${during.inView}, tapado ${during.covered})`);
              await keys(DRAFT);
              assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
            }
            const failure = mode === 'corte' ? `El turno de Coordi terminó sin respuesta: ${FAILED}` : `No ha podido responder: ${FAILED}`;
            await waitUntil(async () => {
              const v = await chatState();
              return v.failures.some((f) => f.startsWith(failure)) && v.retry.length === 1 || null;
            }, driver, chatState);
            await settle();
            const failed = await note(`${mode}-fallo`);
            await capture(`${mode}-fallo`);
            const shown = await chatState();
            // El aviso se ve donde iba la respuesta, dice quién y qué pasó, y se anuncia con qué hacer.
            assert.deepEqual(shown.retry, [{ text: 'Reintentar', disabled: false, aria: null }], `${mode}: «Reintentar» tras el fallo`);
            assert.equal(shown.failures.length, 1, `${mode}: el fallo se cuenta ${shown.failures.length} veces: ${JSON.stringify(shown.failures)}`);
            assert.equal(shown.announced, ANNOUNCED, `${mode}: el lector de pantalla oye «${shown.announced}»`);
            assert.ok(shown.live, `${mode}: el anuncio no está en una región viva educada`);
            assert.equal(shown.streaming, 0, `${mode}: tras el fallo, la conversación sigue «pensando»`);
            assert.equal(shown.requests, 1, `${mode}: tras el fallo, el encargo se ve ${shown.requests} veces`);
            assert.equal(shown.pending, 0, `${mode}: tras el fallo, el encargo queda pendiente de envío`);
            if (mode === 'parcial') {
              assert.ok((await text()).includes('Empiezo a resumir la reunión'), 'parcial: se pierde lo que Coordi ya había escrito');
            }
            // El fallo no roba el foco: sigue en el campo, donde se escribe el borrador.
            assert.ok(failed.at.startsWith('textarea#msg') && failed.inView && !failed.covered,
              `${mode}: tras el fallo, el foco queda en ${failed.at} (en la ventana ${failed.inView}, tapado ${failed.covered})`);
            if (mode !== 'corte') await keys(DRAFT);
            assert.equal(await execute('return document.activeElement.value'), DRAFT, `${mode}: el borrador no queda en el campo`);
            assert.equal(await fitsWidth(), true, `${mode}: tras el fallo, el chat no cabe a lo ancho`);
            assert.deepEqual(await journey('sent'), [{ channel: 'canal-coordi', text: REQUEST, attachments: [] }], `${mode}: el encargo no llegó una vez`);

            // Mayús+Tab hasta «Reintentar», visible y con indicador de foco.
            await tabUntil(`el.matches('button.retry')`, '«Reintentar»', true);
            visibleOn(`${mode}-reintentar`, await note(`${mode}-reintentar`), 'Reintentar');
            await capture(`${mode}-reintentar`);
            if (mode === 'motor') {
              // Con el reintento retenido en vuelo, Intro dos veces: sale una sola vez y el foco no se va.
              await journey('holdRetries()');
              await keys(enter + enter);
              await waitUntil(async () => (await journey('retriesWaiting')) === 1 || null, driver);
              await keys(enter);
              const flying = await note('motor-en-vuelo');
              await capture('motor-en-vuelo');
              assert.deepEqual((await chatState()).retry, [{ text: 'Reintentando…', disabled: false, aria: 'true' }],
                'motor: con el reintento en vuelo, el botón no dice «Reintentando…»');
              visibleOn('motor-en-vuelo', flying, 'Reintentando…');
              assert.equal((await journey('retries')).length, 1, 'motor: Intro repetido pide otro reintento');
              await journey('releaseRetries()');
            } else {
              await keys(enter);
            }

            // La respuesta de Coordi llega una vez y «Reintentar» desaparece: el foco vuelve al campo.
            await waitUntil(async () => {
              const v = await chatState();
              return v.answers === 1 && v.retry.length === 0 && v.streaming === 0 || null;
            }, driver, chatState);
            await settle();
            const done = await note(`${mode}-respuesta`);
            await capture(`${mode}-respuesta`);
            const after = await chatState();
            assert.equal(after.answers, 1, `${mode}: la respuesta de Coordi sale ${after.answers} veces`);
            assert.equal(after.requests, 1, `${mode}: tras reintentar, el encargo se ve ${after.requests} veces`);
            assert.equal(after.announced, '', `${mode}: tras reintentar se sigue anunciando el fallo`);
            assert.equal((await journey('retries')).length, 1, `${mode}: reintentos pedidos al daemon`);
            assert.equal((await journey('requests.filter((r) => r === "retry_turn")')).length, 1, `${mode}: reintentos que llegaron al daemon`);
            assert.deepEqual(await journey('sent'), [{ channel: 'canal-coordi', text: REQUEST, attachments: [] }], `${mode}: reintentar reenvía el encargo`);
            assert.ok(done.at.startsWith('textarea#msg') && done.inView && !done.covered,
              `${mode}: tras reintentar, el foco queda en ${done.at} («${done.text}»; en la ventana ${done.inView}, tapado ${done.covered})`);
            assert.equal(await execute('return document.activeElement.value'), DRAFT, `${mode}: tras reintentar se pierde el borrador`);
            assert.equal(await fitsWidth(), true, `${mode}: tras reintentar, el chat no cabe a lo ancho`);
            // Mayús+Tab y Tab: el foco recorre el chat sin perderse y vuelve al campo con el borrador.
            await shiftTab();
            const before = await note(`${mode}-mayus-tab`);
            assert.ok(before.at !== 'body' && before.inView && before.ring, `${mode}: Mayús+Tab desde el campo deja el foco en ${before.at}`);
            await tabUntil(`el.id === 'msg'`, 'el campo de mensaje');
            assert.equal(await execute('return document.activeElement.value'), DRAFT, `${mode}: al volver con Tab el campo no trae el borrador`);
          }
          return;
        }
        if (scenario.startsWith('envio-corte')) {
          // Chat de Coordi. Solo Tab, Mayús+Tab e Intro, sin clics ni focus(). El daemon ficticio corta
          // la conexión antes del acuse del primer encargo, en dos cargas: `perdido` (no lo guardó: se
          // reenvía con teclado y el mismo ID) y `recibido` (lo guardó: el historial lo confirma).
          // `cerrado`: lo guardó y la delegación empieza y termina durante el corte. `descartar`: como
          // `perdido`, pero la persona lo descarta. `doble` y `recarga`, como `perdido`; `eco`, como `recibido`.
          const modes = scenario === 'envio-corte-cierre' ? ['cerrado'] as const
            : scenario === 'envio-corte-descartar' ? ['descartar'] as const
            : scenario === 'envio-corte-repetido' ? ['doble', 'eco', 'recarga'] as const : ['perdido', 'recibido'] as const;
          const cutAs = { perdido: 'perdido', recibido: 'recibido', cerrado: 'cerrado', descartar: 'perdido', doble: 'perdido', eco: 'recibido', recarga: 'perdido' } as const;
          /** Reenviado con teclado en la misma carga: el daemon ficticio cuenta el envío cortado y el reenvío. */
          const resent = (mode: string) => mode === 'perdido' || mode === 'doble';
          const evidence: Record<string, unknown> = {};
          type Seen = Focus & { covered: boolean };
          /** Dónde está el foco y si otro elemento tapa su centro. */
          const note = async (step: string): Promise<Seen> => {
            const covered = await execute(`
              const el = document.activeElement;
              if (el === document.body) return true;
              const r = el.getBoundingClientRect();
              const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
              return !hit || !(el === hit || el.contains(hit));`);
            evidence[step] = { ...(await where()), covered };
            if (captures) {
              await mkdir(captures, { recursive: true });
              await writeFile(path.join(captures, `${scenario}-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            }
            return evidence[step] as Seen;
          };
          /** Tab (o Mayús+Tab) hasta el control que cumple `probe` (sobre `el`, el enfocado). */
          const tabUntil = async (probe: string, label: string, back = false) => {
            for (let i = 0; i < 60; i++) {
              if (back) await shiftTab();
              else await keys(TAB);
              if (await execute(`const el = document.activeElement; return !!(${probe});`)) return;
            }
            assert.fail(`${back ? 'Mayús+Tab' : 'Tab'} no alcanza ${label}`);
          };
          /** Sin desplazamiento lateral: ni la página, ni la vista, ni sus textos y botones. */
          const fitsWidth = (): Promise<boolean> => execute(`
            const main = document.querySelector('.main-content');
            return document.documentElement.scrollWidth <= innerWidth && main.scrollWidth <= main.clientWidth + 1
              && [...main.querySelectorAll('p, button, h1, h2, h3, .bubble')].filter((el) => el.checkVisibility())
                .every((el) => el.getBoundingClientRect().right <= innerWidth + 1 && el.scrollWidth <= el.clientWidth + 1)`);
          /** Filas del encargo en el chat: confirmadas (`data-msg`) o pendientes (su estado). */
          const rows = (): Promise<{ id: string | null; pending: boolean; state: string }[]> => execute(`
            return [...document.querySelectorAll('.main-content .user-msg')].filter((row) => row.textContent.includes(arguments[0]))
              .map((row) => ({ id: row.getAttribute('data-msg'), pending: row.classList.contains('pending'),
                state: row.querySelector('.sendstate')?.textContent.replace(/\\s+/g, ' ').trim() ?? '' }));`, [REQUEST]);
          const resend = (): Promise<{ disabled: boolean } | null> => execute(`
            const b = [...document.querySelectorAll('.main-content .sendstate button')].find((x) => x.textContent.trim() === 'Enviar de nuevo');
            return b ? { disabled: b.disabled } : null;`);
          const saved = (): Promise<number> => execute(`return JSON.parse(localStorage.getItem('omabot.compositor') ?? '{}').outbox?.length ?? 0`);
          const visibleOn = (step: string, seen: Seen, label: string) => {
            assert.equal(seen.text, label, `${step}: el foco está en ${seen.at} («${seen.text}»)`);
            assert.ok(seen.inView && !seen.covered && seen.ring,
              `${step}: «${label}» fuera de la ventana (${seen.inView}), tapado (${seen.covered}) o sin indicador (${seen.ring})`);
          };

          for (const mode of modes) {
            await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/journey-gallery.html?start=chat` });
            assert.equal(await execute('return innerWidth'), width);
            await waitUntil(() => execute('return !!document.querySelector("#msg") && !!document.querySelector(".welcome")'), driver);
            await tabTo('#right-panel-toggle');
            await tabTo('#msg', 'form button[aria-label="Adjuntar ficheros"]', 'form button[type="submit"]');
            await keys(REQUEST);
            await journey(`cutOnSend("${cutAs[mode]}")`);
            await keys(enter);

            // Sin acuse: una sola burbuja, en duda, sin poder reenviarla mientras no hay conexión.
            await waitUntil(async () => (await rows()).some((r) => r.state.startsWith('No sabemos si llegó')) || null, driver, text);
            await settle();
            const cut = await note(`${mode}-corte`);
            await capture(`${mode}-corte`);
            assert.equal(await journey('down'), true, `${mode}: la conexión no llegó a cortarse`);
            const doubtful = await rows();
            assert.equal(doubtful.length, 1, `${mode}: durante el corte, el encargo se ve ${doubtful.length} veces`);
            assert.ok(doubtful[0].pending && doubtful[0].state.startsWith('No sabemos si llegó. Si lo envías de nuevo, podría duplicarse.'),
              `${mode}: durante el corte, el encargo dice «${doubtful[0].state}»`);
            assert.deepEqual(await resend(), { disabled: true }, `${mode}: sin conexión se puede reenviar`);
            assert.equal(await saved(), 1, `${mode}: el envío en duda no queda guardado en la bandeja`);
            assert.ok(cut.at.startsWith('textarea#msg') && cut.inView && !cut.covered,
              `${mode}: tras Intro, el foco queda en ${cut.at} (en la ventana ${cut.inView}, tapado ${cut.covered})`);
            assert.equal(await execute('return document.activeElement.value'), '', `${mode}: el texto sigue en el campo y en la burbuja`);
            assert.equal(await execute('return document.querySelectorAll(".dispatch-badge").length'), 0);
            assert.equal(await fitsWidth(), true, `${mode}: durante el corte, el chat no cabe a lo ancho`);
            assert.equal((await journey('attempts')).length, 1);

            if (mode === 'recarga') {
              // Se recarga la app con el envío en duda en la bandeja guardada. El daemon ficticio
              // vuelve vacío y conectado: no lo guardó. La app no debe reenviarlo sola.
              await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/journey-gallery.html?start=chat` });
              await waitUntil(async () => (await resend())?.disabled === false || null, driver, text);
              await settle();
              assert.deepEqual((await rows()).map((r) => [r.pending, r.state.startsWith('No sabemos si llegó')]), [[true, true]],
                'recarga: tras recargar, el encargo no sigue en duda una sola vez');
              assert.equal(await saved(), 1, 'recarga: tras recargar, el envío no sigue en la bandeja guardada');
              assert.deepEqual(await journey('attempts'), [], 'recarga: la app lo reenvía sola al recargar');
              assert.equal(await fitsWidth(), true, 'recarga: tras recargar, el chat no cabe a lo ancho');
              await tabUntil(`el.textContent.trim() === 'Enviar de nuevo'`, '«Enviar de nuevo»', true);
              visibleOn('recarga-reenviar', await note('recarga-reenviar'), 'Enviar de nuevo');
              await capture('recarga-reenviar');
              await keys(enter);
            } else {
              if (mode === 'eco') await journey('echoOnReconnect()');
              assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
            }
            if (mode === 'doble') {
              // Con el reenvío retenido en vuelo, Intro dos veces seguidas: sale una sola vez.
              await waitUntil(async () => (await resend())?.disabled === false || null, driver, text);
              await settle();
              await journey('holdSends()');
              await tabUntil(`el.textContent.trim() === 'Enviar de nuevo'`, '«Enviar de nuevo»', true);
              visibleOn('doble-reenviar', await note('doble-reenviar'), 'Enviar de nuevo');
              await keys(enter + enter);
              await waitUntil(async () => (await journey('sendsWaiting')) === 1 || null, driver);
              await keys(enter);
              await settle();
              const flying = await note('doble-en-vuelo');
              await capture('doble-en-vuelo');
              assert.deepEqual((await rows()).map((r) => [r.pending, r.state]), [[true, 'Enviando…']],
                'doble: con el reenvío en vuelo, el encargo no se ve una vez «Enviando…»');
              assert.equal((await journey('attempts')).length, 2, 'doble: Intro repetido reenvía otra vez');
              // Sin el botón, que desaparece con «Enviando…», el foco pasa al campo, no a la página.
              assert.ok(flying.at.startsWith('textarea#msg') && flying.inView && !flying.covered,
                `doble: con el reenvío en vuelo, el foco queda en ${flying.at} (en la ventana ${flying.inView}, tapado ${flying.covered})`);
              assert.equal(await execute('return document.activeElement.value'), '', 'doble: el Intro repetido deja texto en el campo');
              assert.equal(await fitsWidth(), true, 'doble: con el reenvío en vuelo, el chat no cabe a lo ancho');
              await journey('releaseSends()');
            }
            if (mode === 'descartar') {
              // El historial no lo trae: Mayús+Tab hasta «Descartar» e Intro.
              await waitUntil(async () => (await resend())?.disabled === false || null, driver, text);
              await settle();
              await tabUntil(`el.textContent.trim() === 'Descartar' && !!el.closest('.sendstate')`, '«Descartar»', true);
              visibleOn('descartar', await note('descartar'), 'Descartar');
              await capture('descartar');
              await keys(enter);
              await waitUntil(async () => (await rows()).length === 0 || null, driver, text);
              await settle();
              const gone = await note('descartado');
              await capture('descartado');
              assert.ok(gone.at !== 'body', 'tras «Descartar», el foco cae a la página');
              assert.ok(gone.at.startsWith('textarea#msg') && gone.inView && !gone.covered,
                `tras «Descartar», el foco queda en ${gone.at} («${gone.text}»; en la ventana ${gone.inView}, tapado ${gone.covered})`);
              assert.equal(await execute('return document.activeElement.value'), '', 'tras «Descartar», el campo trae texto');
              assert.equal(await saved(), 0, 'tras «Descartar», el envío sigue en la bandeja guardada');
              assert.equal(await execute(`return document.querySelectorAll('.main-content .user-msg, .main-content .bubble.bot, .dispatch-msg').length`), 0,
                'tras «Descartar» quedan mensajes en el chat');
              assert.deepEqual(await journey('sent'), [], 'tras «Descartar», el daemon ficticio guardó el mensaje');
              assert.equal((await journey('attempts')).length, 1, 'tras «Descartar» se reenvió');
              assert.equal(await fitsWidth(), true, 'tras «Descartar», el chat no cabe a lo ancho');
              // Mayús+Tab y Tab: el foco recorre el chat sin perderse y vuelve al campo.
              await shiftTab();
              const before = await note('descartado-mayus-tab');
              assert.ok(before.at !== 'body' && before.inView && before.ring, `tras «Descartar», Mayús+Tab deja el foco en ${before.at}`);
              await tabUntil(`el.id === 'msg'`, 'el campo de mensaje');
              continue;
            }
            if (mode === 'perdido') {
              // El historial no lo trae: sigue en duda y ya se puede reenviar, con el mismo ID.
              await waitUntil(async () => (await resend())?.disabled === false || null, driver, text);
              await settle();
              assert.deepEqual((await rows()).map((r) => r.pending), [true], 'perdido: al reconectar, el encargo no sigue en duda una sola vez');
              assert.deepEqual(await journey('sent'), [], 'perdido: el daemon ficticio guardó el mensaje');
              await tabUntil(`el.textContent.trim() === 'Enviar de nuevo'`, '«Enviar de nuevo»', true);
              visibleOn('perdido-reenviar', await note('perdido-reenviar'), 'Enviar de nuevo');
              await capture('perdido-reenviar');
              await keys(enter);
            }

            // Una sola burbuja confirmada, la tarjeta del encargo y la respuesta de Coordi.
            await waitUntil(async () => (await text()).includes('Se lo encargo a Redactor')
              && await execute('return document.querySelectorAll(".dispatch-badge").length === 1') || null, driver, text);
            await settle();
            const done = await note(`${mode}-recuperado`);
            await capture(`${mode}-recuperado`);
            const final = await rows();
            assert.equal(final.length, 1, `${mode}: al reconectar, el encargo se ve ${final.length} veces`);
            assert.ok(!final[0].pending && final[0].id, `${mode}: al reconectar, el encargo sigue pendiente («${final[0].state}»)`);
            assert.equal(await saved(), 0, `${mode}: el envío sigue en la bandeja guardada`);
            assert.deepEqual(await journey('sent'), [{ channel: 'canal-coordi', text: REQUEST, attachments: [] }], `${mode}: el daemon no lo guardó una vez`);
            const tries: { channel: string; clientId?: string }[] = await journey('attempts');
            assert.equal(tries.length, resent(mode) ? 2 : 1, `${mode}: ${tries.length} envíos al daemon`);
            assert.ok(tries.every((a) => a.channel === 'canal-coordi' && a.clientId && a.clientId === tries[0].clientId),
              `${mode}: el reenvío cambia de canal o de ID`);
            assert.equal(await execute(`return document.querySelectorAll('.main-content .dispatch-msg').length`), 1, `${mode}: la tarjeta del encargo no sale una vez`);
            assert.equal((await text()).split('Se lo encargo a Redactor').length - 1, 1, `${mode}: la respuesta de Coordi no sale una vez`);
            if (mode === 'cerrado') {
              // El fin llegó durante el corte: la tarjeta lo dice y el aviso con el informe sale una vez.
              await waitUntil(async () => (await dispatchLine())?.text.includes('Terminado') || null, driver, dispatchLine);
              const line = await dispatchLine();
              assert.equal(line.text, 'Redactor · Resumir la reunión de ayer · Terminado · 01:06', `cerrado: la tarjeta dice «${line.text}»`);
              assert.ok(line.fits, 'cerrado: la tarjeta del encargo no cabe');
              assert.deepEqual(await execute(`return {
                notices: [...document.querySelectorAll('.bubble.bot')].filter((b) => b.textContent.includes('Redactor ha terminado')).length,
                reports: [...document.querySelectorAll('.bubble.bot')].filter((b) => b.textContent.includes('acuerdos, responsables y próxima reunión el jueves')).length };`),
              { notices: 1, reports: 1 }, 'cerrado: el aviso de Coordi con el informe no sale una vez');
              assert.equal(await execute(`return document.querySelectorAll('.main-content .sendstate').length`), 0, 'cerrado: queda un envío en duda');
              await capture('cerrado-terminado');
            }
            assert.equal(await fitsWidth(), true, `${mode}: al reconectar, el chat no cabe a lo ancho`);
            // El foco sigue en un control útil y visible: el campo de mensaje, listo para escribir.
            assert.ok(done.at.startsWith('textarea#msg') && done.inView && !done.covered,
              `${mode}: al recuperar el encargo, el foco queda en ${done.at} («${done.text}»; en la ventana ${done.inView}, tapado ${done.covered})`);
            assert.equal(await execute('return document.activeElement.value'), '', `${mode}: el campo trae texto`);
            // Mayús+Tab y Tab: el foco recorre el chat sin perderse y vuelve al campo.
            await shiftTab();
            const before = await note(`${mode}-mayus-tab`);
            assert.ok(before.at !== 'body' && before.inView && before.ring, `${mode}: Mayús+Tab desde el campo deja el foco en ${before.at}`);
            await tabUntil(`el.id === 'msg'`, 'el campo de mensaje');
            const back = await note(`${mode}-tab`);
            assert.ok(back.inView && !back.covered, `${mode}: el campo de mensaje no se ve al volver con Tab`);
          }
          return;
        }
        if (scenario === 'informe-lento') {
          // Lectura de los intentos retenida y sin caché: la entrega llega durante un corte, así que
          // la app solo la conoce por `list_dispatches`. Tres casos, cada uno en una carga nueva.
          const evidence: Record<string, unknown> = {};
          const note = async (step: string) => {
            evidence[step] = await where();
            if (captures) await writeFile(path.join(captures, `informe-lento-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            return evidence[step] as Focus;
          };
          const resultText = (): Promise<string | null> => execute(`return document.querySelector('.tasks aside .result')?.innerText.replace(/\\s+/g, ' ').trim() ?? null`);
          const report = '#right-panel ul.delegations button';
          const loading = () => waitUntil(async () => (await resultText())?.includes('Leyendo el informe') || null, driver, resultText);
          const loaded = async () => {
            await waitUntil(async () => /Redactor · Terminado/.test(await resultText() ?? '') || null, driver, resultText);
            await settle();
          };
          const release = async () => {
            await journey('holdDispatches(false)');
            await waitUntil(async () => (await journey('dispatchesWaiting')) === 0 || null, driver);
            await settle();
          };
          /** Carga nueva: encarga por teclado, termina sin que la app lo oiga y abre Tareas desde el panel. */
          const open = async (fails: boolean) => {
            await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/journey-gallery.html?start=chat` });
            assert.equal(await execute('return innerWidth'), width);
            await waitUntil(() => execute('return !!document.querySelector("#msg") && !!document.querySelector(".welcome")'), driver);
            await tabTo('#right-panel-toggle');
            await tabTo('#msg', 'form button[aria-label="Adjuntar ficheros"]', 'form button[type="submit"]');
            await keys(REQUEST);
            await keys(enter);
            await waitUntil(() => execute('return !!document.querySelector(".dispatch-badge")'), driver, text);
            await journey('holdDispatches(true)');
            await journey(`failDispatches(${fails})`);
            await journey('finishOffline()');
            await waitUntil(async () => (await text()).includes('Redactor ha terminado') || null, driver, text);
            await tabTo('#right-panel-toggle');
            await keys(enter);
            await waitUntil(() => focused('#right-tab-bot'), driver, () => execute('return document.activeElement.id'));
            await keys(RIGHT); // «Te necesita»
            await waitUntil(async () => (await nowPanel())?.includes('Redactor') || null, driver, nowPanel);
            await tabTo(report);
            const label = await execute('return document.activeElement.textContent.trim()') as string;
            await keys(enter);
            await loading();
            await settle();
            return label;
          };

          // Sin caché, el panel aún no sabe que terminó: ofrece «Seguir en Tareas».
          // 1. La persona elige dónde poner el foco mientras se lee el informe: la carga no se lo quita.
          evidence['1-boton'] = await open(false);
          await capture('1-leyendo');
          await note('1-leyendo');
          await keys(TAB);
          await keys(TAB);
          const chosen = await note('1-elegido');
          await release();
          await loaded();
          const afterLoad = await note('1-tras-cargar');
          await capture('1-cargado');
          expect(chosen.at !== 'body', `1: Tab durante la lectura deja el foco en ${chosen.at}`);
          expect(afterLoad.at === chosen.at && afterLoad.text === chosen.text,
            `1: al llegar el informe el foco pasa de ${chosen.at} («${chosen.text}») a ${afterLoad.at} («${afterLoad.text}»)`);
          for (const round of [1, 2]) {
            await journey(`touch("Repaso ${round} del resumen.")`);
            await settle();
            const after = await note(`1-tras-actualizacion-${round}`);
            expect(after.at === chosen.at && after.text === chosen.text, `1: la actualización ${round} movió el foco a ${after.at}`);
          }

          /** La lectura falla; la persona llega a «Volver a intentar» con Tab y lo pulsa con la lectura retenida. */
          const retry = async (step: string) => {
            await release();
            await waitUntil(async () => (await resultText())?.includes('No se pudo leer el informe') || null, driver, resultText);
            await settle();
            await note(`${step}-error`);
            await capture(`${step}-error`);
            await tabTo('.tasks aside .result button.btn');
            await journey('failDispatches(false)');
            await journey('holdDispatches(true)');
            await keys(enter); // «Volver a intentar»
            await loading();
            await settle();
          };

          // 2. La persona sale de la tarea mientras se reintenta: la petición de foco se olvida y,
          // al volver con el informe ya leído, nada salta.
          evidence['2-boton'] = await open(true);
          await retry('2');
          await tabTo('.tasks .team button.chip');
          await keys(enter); // Actividad de un bot: la tarea deja de estar elegida.
          await waitUntil(async () => (await execute(`return document.getElementById('task-title-tarea-resumen')?.getAttribute('aria-pressed')`)) === 'false' || null, driver);
          const left = await note('2-fuera');
          await release();
          const afterLeft = await note('2-fuera-tras-cargar');
          await capture('2-fuera');
          expect(afterLeft.at === left.at && afterLeft.text === left.text, `2: fuera de la tarea, el informe movió el foco a ${afterLeft.at}`);
          assert.equal(await execute(`return document.getElementById('tasks-done-summary').parentElement.open`), true, '2: el informe sin revisar abre Terminada');
          await tabTo('#task-title-tarea-resumen');
          await keys(enter); // Vuelve a la tarea: el informe ya está leído.
          await loaded();
          const back = await note('2-vuelta');
          await capture('2-vuelta');
          expect(back.at === 'button#task-title-tarea-resumen.title', `2: al volver a la tarea, el foco salta a ${back.at} («${back.text}»)`);
          await journey('touch("Repaso tras volver.")');
          await settle();
          const backAfter = await note('2-vuelta-tras-actualizacion');
          expect(backAfter.at === back.at, `2: la actualización tras volver movió el foco a ${backAfter.at}`);

          // 3. La lectura falla; la persona reintenta con Intro y el foco se ve en todo momento.
          evidence['3-boton'] = await open(true);
          await retry('3');
          const retrying = await note('3-reintentando');
          await capture('3-reintentando');
          await release();
          await loaded();
          const retried = await note('3-tras-reintentar');
          await capture('3-tras-reintentar');
          expect(retrying.at !== 'body' && retrying.ring && retrying.inView,
            `3: mientras se reintenta, el foco queda en ${retrying.at} (indicador ${retrying.ring}, en la ventana ${retrying.inView})`);
          expect(retried.at === 'section.result' && retried.ring && retried.inView,
            `3: tras reintentar, el foco queda en ${retried.at} (indicador ${retried.ring}, en la ventana ${retried.inView})`);
          await keys(TAB);
          const afterRetry = await note('3-tab');
          expect(afterRetry.result !== null && afterRetry.text === 'Abrir el chat de Coordi', `3: Tab tras reintentar llega a ${afterRetry.at} («${afterRetry.text}»)`);
          await journey('touch("Repaso tras reintentar.")');
          await settle();
          expect((await note('3-tras-actualizacion')).text === 'Abrir el chat de Coordi', '3: la actualización tras reintentar movió el foco');

          // 4. El reintento también falla y el informe llega después en una actualización de fondo.
          // Si el foco estaba en el aviso o en su «Volver a intentar», pasa al Resultado, no a body.
          for (const [step, onButton] of [['4a', false], ['4b', true]] as const) {
            evidence[`${step}-boton`] = await open(true);
            await release();
            await waitUntil(async () => (await resultText())?.includes('No se pudo leer el informe') || null, driver, resultText);
            await settle();
            await tabTo('.tasks aside .result button.btn');
            await journey('holdDispatches(true)');
            await keys(enter); // «Volver a intentar», que vuelve a fallar.
            await loading();
            await release();
            await waitUntil(async () => (await resultText())?.includes('No se pudo leer el informe') || null, driver, resultText);
            await settle();
            if (onButton) await tabTo('.tasks aside .result button.btn');
            const failed = await note(`${step}-fallo-repetido`);
            await capture(`${step}-fallo-repetido`);
            expect(failed.at === (onButton ? 'button.btn' : 'section.result'),
              `${step}: tras el segundo fallo, el foco queda en ${failed.at} («${failed.text}»)`);
            await journey(`touch("Informe tardío ${step}.")`);
            await loaded();
            const late = await note(`${step}-informe-tardio`);
            await capture(`${step}-informe-tardio`);
            expect(late.at === 'section.result' && /Redactor · Terminado/.test(late.result ?? '') && late.ring && late.inView,
              `${step}: al llegar el informe, el foco queda en ${late.at} (indicador ${late.ring}, en la ventana ${late.inView})`);
          }

          // 5. Con el foco en el segundo aviso de error de una tarea, otra tarea con su informe ya
          // terminado se abre sin pedir foco (como un enlace): el foco del aviso no pasa a ese informe.
          evidence['5-boton'] = await open(true);
          await release();
          await waitUntil(async () => (await resultText())?.includes('No se pudo leer el informe') || null, driver, resultText);
          await settle();
          await tabTo('.tasks aside .result button.btn');
          await journey('holdDispatches(true)');
          await keys(enter); // «Volver a intentar», que vuelve a fallar.
          await loading();
          await release();
          await waitUntil(async () => (await resultText())?.includes('No se pudo leer el informe') || null, driver, resultText);
          await settle();
          await tabTo('.tasks aside .result button.btn');
          const otherFailed = await note('5-fallo-repetido');
          expect(otherFailed.at === 'button.btn', `5: tras el segundo fallo, el foco queda en ${otherFailed.at}`);
          await journey('finishOther()');
          await journey('openTask("tarea-web")');
          await waitUntil(async () => (await resultText())?.includes('dos erratas corregidas') || null, driver, resultText);
          await settle();
          const other = await note('5-otra-tarea');
          await capture('5-otra-tarea');
          expect(other.at !== 'section.result', `5: al abrir otra tarea, el foco del aviso salta a su Resultado (${other.at})`);
          assert.deepEqual(problems, []);
          return;
        }
        if (scenario === 'informe-teclado') {
          // Sin clics ni focus(): Tab, Mayús+Tab, flechas e Intro, como la persona.
          const evidence: Record<string, unknown> = {};
          const note = async (step: string) => {
            evidence[step] = await where();
            if (captures) await writeFile(path.join(captures, `informe-teclado-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            return evidence[step] as Focus;
          };
          assert.equal(await execute('return innerWidth'), width);
          await waitUntil(() => execute('return !!document.querySelector("#msg") && !!document.querySelector(".welcome")'), driver);
          await tabTo('#right-panel-toggle');
          await tabTo('#msg', 'form button[aria-label="Adjuntar ficheros"]', 'form button[type="submit"]');
          await keys(REQUEST);
          await keys(enter);
          await waitUntil(() => execute('return !!document.querySelector(".dispatch-badge")'), driver, text);
          assert.equal(await finish(), true);
          await waitUntil(async () => (await text()).includes('Redactor ha terminado') || null, driver, text);
          await tabTo('#right-panel-toggle');
          await keys(enter);
          await waitUntil(() => focused('#right-tab-bot'), driver, () => execute('return document.activeElement.id'));
          await keys(RIGHT); // «Te necesita»
          await waitUntil(async () => (await nowPanel())?.includes('Redactor entregó') || null, driver, nowPanel);
          const report = '#right-panel ul.delegations button';
          await tabTo(report);
          assert.equal(await execute('return document.activeElement.textContent.trim()'), 'Ver el informe en Tareas');
          await capture('boton-informe');
          await keys(enter);
          await waitUntil(() => execute('return document.querySelector(".tasks aside .result .rtext") ? true : null'), driver, text);
          // El foco lo pone la app al pintar el informe: se espera un poco por si llega tarde.
          const opened = await soon(where, (v) => v.at.startsWith('section.result'));
          await note('tras-intro');
          await capture('resultado-con-foco');
          assert.equal(opened.at, 'section.result', `tras Intro, el foco queda en ${opened.at} («${opened.text}»)`);
          assert.match(opened.result ?? '', /^Resultado Redactor · Terminado[\s\S]*acuerdos, responsables y próxima reunión el jueves/i);
          assert.equal(opened.ring, true, 'el Resultado enfocado no muestra indicador de foco');
          assert.equal(opened.inView, true, 'el Resultado enfocado no cabe en la ventana');
          assert.equal(await execute(`return document.getElementById('task-title-tarea-resumen')?.getAttribute('aria-pressed')`), 'true',
            'la tarea elegida no es la del encargo');
          // Tab sigue desde el Resultado, no desde el principio de la página.
          await keys(TAB);
          const next = await note('tras-tab');
          assert.ok(next.result !== null && next.text === 'Abrir el chat de Coordi', `Tab tras el Resultado llega a ${next.at} («${next.text}»)`);
          assert.equal(next.ring, true, 'el botón tras el Resultado no muestra indicador de foco');
          await shiftTab();
          const back = await note('tras-mayus-tab');
          assert.ok(back.result === null && back.at !== 'body', `Mayús+Tab desde el Resultado deja el foco en ${back.at}`);
          await keys(TAB);
          assert.equal((await note('vuelta')).text, 'Abrir el chat de Coordi');
          // Actualizaciones de fondo: la tarea, su intento y la bandeja cambian; el foco no se mueve.
          for (const round of [1, 2]) {
            await journey(`touch("Repaso ${round} del resumen.")`);
            await waitUntil(() => execute(`return document.querySelector('#task-title-tarea-resumen')?.closest('article')
              ?.querySelector('.note')?.textContent.includes(arguments[0]) || null`, [`Repaso ${round}`]), driver, text);
            await settle();
            const after = await note(`tras-actualizacion-${round}`);
            assert.equal(after.text, 'Abrir el chat de Coordi', `la actualización ${round} movió el foco a ${after.at}`);
          }
          await capture('foco-tras-actualizar');
          assert.deepEqual(await journey('sent'), [{ channel: 'canal-coordi', text: REQUEST, attachments: [] }]);
          return;
        }
        const list = '#right-panel ul[aria-label="Pendientes"]';
        assert.equal(await execute('return innerWidth'), width);
        await waitUntil(() => execute('return !!document.querySelector("#msg") && !!document.querySelector(".welcome")'), driver);
        const attach = 'form button[aria-label="Adjuntar ficheros"]';
        const send = 'form button[type="submit"][aria-label="Enviar"]';
        // El chat puede enfocar el campo al montarse. Partimos de la cabecera.
        await tabTo('#right-panel-toggle');
        await tabTo('#msg', attach, send);
        assert.match(await execute('return document.activeElement.labels[0].textContent'), /Mensaje para Coordi/);
        await keys(REQUEST);
        assert.equal(await execute('return document.activeElement.value'), REQUEST);
        if (scenario === 'teclado-boton') {
          await tabTo(attach, send, '#msg');
          await tabTo(send, '#msg');
        }
        await keys(enter);
        await waitUntil(() => execute('return !!document.querySelector(".dispatch-badge")'), driver, text);
        await journey('requestPermission("web")');
        await journey('requestPermission("write")');
        await tabTo('#right-panel-toggle');
        await keys(enter);
        // El panel se carga bajo demanda y enfoca su primera pestaña al montarse.
        await waitUntil(() => focused('#right-tab-bot'), driver, () => execute('return document.activeElement.id'));
        await keys('\uE014'); // Flecha derecha
        assert.ok(await focused('#right-tab-attention[aria-selected="true"]'));
        await waitUntil(() => item('permiso-escribir'), driver, head);
        await tabTo(list, `${list} button`);
        assert.ok((await item('permiso-web'))?.selected);
        await keys('\uE015'); // Flecha abajo
        assert.ok(await focused(list));
        assert.ok((await item('permiso-escribir'))?.selected);
        assert.equal(await execute(`return document.querySelector('#right-panel .inbox [aria-live="polite"]').textContent.trim()`),
          '2 de 2: Aprobación. Escribe el fichero notas/resumen-reunion.md');
        assert.deepEqual(await journey('answers'), []);
        await capture('seleccion');
        if (scenario === 'teclado-boton') {
          const selected = `${list} [aria-current="true"]`;
          const approve = `${selected} button[data-keyboard-decision="approve"]`;
          const deny = `${selected} button[data-keyboard-decision="deny"]`;
          await tabTo(`${selected} button.main`, approve, deny, list);
          await tabTo(approve, deny, list);
          assert.match(await execute('return document.activeElement.textContent'), /Permitir una vez/);
          await keys(enter);
        } else {
          await keys('a');
        }
        await waitUntil(async () => (await head()) === '1 cosa pendiente', driver, head);
        assert.ok(await focused(list) || (await item('permiso-web'))?.focused, 'foco en la lista o su única tarjeta');
        assert.ok((await item('permiso-web'))?.selected);
        assert.equal(await item('permiso-escribir'), null);
        assert.match(await execute(`return document.querySelector('#right-panel .inbox .outcome[role="status"]').textContent`),
          /Permitido una vez a «Redactor»/);
        assert.deepEqual(await journey('sent'), [{ channel: 'canal-coordi', text: REQUEST, attachments: [] }]);
        assert.deepEqual(await journey('requests.filter(r => r.startsWith("answer_question"))'), ['answer_question']);
        assert.deepEqual(await journey('answers'), [{ id: 'permiso-escribir', answer: 'Permitir' }]);
        assert.deepEqual(await journey('grants'), []);
        await capture('resultado');
        if (scenario === 'permiso-informe-teclado') {
          // Sigue desde el permiso decidido: informe en Tareas y vuelta al chat, solo con teclado.
          const evidence: Record<string, unknown> = {};
          const note = async (step: string) => {
            evidence[step] = await where();
            if (captures) await writeFile(path.join(captures, `permiso-informe-teclado-foco-${width}.json`), JSON.stringify(evidence, null, 2));
            return evidence[step] as Focus;
          };
          assert.equal(await finish(), true);
          await waitUntil(async () => (await nowPanel())?.includes('Redactor entregó') || null, driver, nowPanel);
          const report = '#right-panel ul.delegations button';
          await tabTo(report);
          assert.equal(await execute('return document.activeElement.textContent.trim()'), 'Ver el informe en Tareas');
          await capture('boton-informe');
          await keys(enter);
          await waitUntil(() => execute('return document.querySelector(".tasks aside .result .rtext") ? true : null'), driver, text);
          const opened = await soon(where, (v) => v.at.startsWith('section.result'));
          await note('tras-intro-informe');
          await capture('resultado-con-foco');
          assert.equal(opened.at, 'section.result', `tras Intro, el foco queda en ${opened.at} («${opened.text}»)`);
          assert.match(opened.result ?? '', /^Resultado Redactor · Terminado[\s\S]*acuerdos, responsables y próxima reunión el jueves/i);
          assert.equal(opened.ring, true, 'el Resultado enfocado no muestra indicador de foco');
          assert.equal(opened.inView, true, 'el Resultado enfocado no cabe en la ventana');
          assert.equal(await execute(`return document.getElementById('task-title-tarea-resumen')?.getAttribute('aria-pressed')`), 'true',
            'la tarea elegida no es la del encargo');
          await keys(TAB);
          const toChat = await note('tras-tab');
          assert.ok(toChat.result !== null && toChat.text === 'Abrir el chat de Coordi', `Tab tras el Resultado llega a ${toChat.at} («${toChat.text}»)`);
          await keys(enter);
          await waitUntil(() => execute('return document.querySelector("#msg") ? true : null'), driver, text);
          const back = await soon(where, (v) => v.at.startsWith('textarea#msg'));
          await note('vuelta-al-chat');
          await capture('vuelta-al-chat');
          assert.ok(back.at.startsWith('textarea#msg') || back.at.startsWith('input#msg'), `de vuelta en el chat, el foco queda en ${back.at} («${back.text}»)`);
          assert.equal(await execute('return document.activeElement.value'), '', 'al volver, el campo del chat trae texto');
          await settle();
          assert.deepEqual(await journey('sent'), [{ channel: 'canal-coordi', text: REQUEST, attachments: [] }], 'volver al chat envía mensajes');
          assert.deepEqual(await journey('answers'), [{ id: 'permiso-escribir', answer: 'Permitir' }], 'volver al chat responde algo más');
        }
        return;
      }
      if (scenario === 'reacciones') {
        await waitUntil(() => execute('return !!document.querySelector(".welcome svg")'), driver, text);
        await execute('return document.fonts.ready.then(() => true)');
        for (const [state, label, motion] of [
          ['sleeping', 'durmiendo', 'sleep'],
          ['celebrating', 'celebrando', 'hop'],
          ['idle', 'en reposo', 'breathe'],
        ]) {
          await execute('return window.__journey.react(arguments[0])', [state]);
          await settle();
          const pet = await execute(`
            const svg = document.querySelector('.welcome svg');
            const r = svg.getBoundingClientRect();
            const viewport = svg.closest('.thread').getBoundingClientRect();
            return {
              label: svg.getAttribute('aria-label'),
              motion: svg.querySelector('g').classList.contains(arguments[0]),
              visible: r.height > 0 && r.top >= viewport.top && r.bottom <= viewport.bottom,
            };`, [motion]);
          await capture(state);
          assert.ok(pet.label.endsWith(', ' + label), pet.label);
          assert.ok(pet.motion, state);
          assert.ok(pet.visible, 'Mascota recortada en ' + state);
        }
        return;
      }
      if (firstAddition) {
        assert.equal(await execute('return innerWidth'), width);
        const proposal = '.card:has([data-proposal="writer"])';
        await waitUntil(() => execute('return document.querySelector(arguments[0])?.innerText.includes("IA sugerida: Claude Code") ?? false', [proposal]), driver, text);
        assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'claude' }]);
        await capture('propuesta');
        // El clic de WebDriver puede desplazar hasta «Añadir»; después del alta nadie desplaza nada.
        await click(`${proposal} button`, 'Añadir Redactor al equipo');
        await waitUntil(async () => (await text()).includes('Ya está en tu equipo') || null, driver, text);
        const shownAfterAddition = () => execute(`
          /** Visible entero en la ventana y en cada contenedor con desplazamiento que lo recorte. */
          const shown = (el) => {
            if (!el) return false;
            const r = el.getBoundingClientRect();
            if (!(r.width > 0 && r.height > 0 && r.top >= 0 && r.left >= 0 && r.bottom <= innerHeight && r.right <= innerWidth)) return false;
            for (let node = el.parentElement; node; node = node.parentElement) {
              if (getComputedStyle(node).overflowY === 'visible') continue;
              const box = node.getBoundingClientRect();
              if (r.top < box.top - 1 || r.bottom > box.bottom + 1) return false;
            }
            return true;
          };
          const named = [...document.querySelectorAll('main button')]
            .filter((b) => b.textContent.trim() === 'Continuar al chat' && b.checkVisibility());
          const button = named[0];
          const step = document.querySelector('.card .next-step');
          const focused = document.activeElement;
          const style = button ? getComputedStyle(button) : null;
          const description = (button?.getAttribute('aria-describedby') ?? '').split(' ')
            .map((id) => document.getElementById(id)?.textContent ?? '').join(' ').replace(/\\s+/g, ' ');
          return {
            buttons: named.length,
            primary: !!button?.classList.contains('primary'),
            stepShown: shown(step),
            buttonShown: shown(button),
            focused: !!button && focused === button,
            outline: !!style && style.outlineStyle !== 'none' && parseFloat(style.outlineWidth) >= 2,
            opensCoordi: /abre el chat con Coordi/i.test(description),
            otherProposals: [...document.querySelectorAll('.card button')]
              .filter((b) => b.textContent.trim().startsWith('Añadir') && !b.disabled).length,
          };`);
        await settle();
        const after = await shownAfterAddition();
        await capture('alta');
        assert.deepEqual(after, {
          buttons: 1, primary: true, stepShown: true, buttonShown: true, focused: true, outline: true,
          opensCoordi: true, otherProposals: 2,
        }, 'tras el alta, sin desplazar');
        if (scenario === 'alta-intro') {
          await command('POST', '/actions', { actions: [{ type: 'key', id: 'keyboard', actions: [
            { type: 'keyDown', value: '' }, { type: 'keyUp', value: '' },
          ] }] });
        } else {
          // Puntero en el centro de lo que se ve: a diferencia del clic de elemento, no desplaza.
          const at = await execute(`
            const r = document.activeElement.getBoundingClientRect();
            return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };`);
          await command('POST', '/actions', { actions: [{ type: 'pointer', id: 'raton', parameters: { pointerType: 'mouse' }, actions: [
            { type: 'pointerMove', duration: 0, x: at.x, y: at.y, origin: 'viewport' },
            { type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 },
          ] }] });
        }
        await waitUntil(async () => (await text()).includes('puedo repartir el trabajo con el equipo') || null, driver, text);
        assert.match(await text(), /¡Hola! Soy Coordi\./);
        await capture('chat');
        assert.deepEqual(await journey('requests.filter((r) => r === "create_bot")'), ['create_bot'], 'una sola alta');
        assert.deepEqual(await journey('team.map(({ name }) => name)'), ['Coordi', 'Redactor']);
        assert.deepEqual(await journey('sent'), []);
        return;
      }
      const checkpoint = async (name: string, selector: string) => {
        await settle();
        const layout = await execute(`
          const el = document.querySelector(arguments[0]);
          const r = el.getBoundingClientRect();
          const fits = node => node.scrollWidth <= node.clientWidth + 1;
          return { width: innerWidth, height: innerHeight, samePage: window.initialJourney === window.__journey,
            fits: document.documentElement.scrollWidth <= innerWidth && fits(el)
              && [...document.querySelectorAll('.main-content, .settings .layout, .settings nav, .settings .content')].every(fits)
              && r.width > 0 && r.height > 0 && r.left >= -1 && r.right <= innerWidth + 1 };`, [selector]);
        await capture(name);
        assert.deepEqual(layout, { width, height, samePage: true, fits: true }, name);
      };
      if (continuous) {
        await waitUntil(() => execute('return !!document.querySelector(".guide .engine-card")'), driver, text);
        await execute('window.initialJourney = window.__journey');
        assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'default' }]);
        assert.match(await text(), /¿Con qué IA quieres trabajar\?/);
        await checkpoint('ia', '.guide');
        await click('.guide button', 'Usar esta IA');
        await checkpoint('acceso', '.guide');
        await click('.guide button', 'Siguiente');
        await checkpoint('mascota', '.guide');
        await execute(`const field = document.querySelector('#guide-name'); field.value = 'Coordi'; field.dispatchEvent(new Event('input', { bubbles: true }))`);
        await click('.guide button', 'Abrir el chat');
        await waitUntil(async () => (await text()).includes('Prueba tu primer encargo'), driver, text);
        assert.doesNotMatch(await text(), /puedo repartir el trabajo/);
        assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'claude' }]);
        await checkpoint('coordi', '.welcome');
        const compact = width === 480;
        const checkMenu = async (open: boolean) => {
          const menu = await execute(`
            const toggle = document.querySelector('button.nav-toggle');
            const settings = document.querySelector('.rail-item.settings');
            return {
              expanded: toggle?.getAttribute('aria-expanded') ?? null,
              visible: settings.checkVisibility({ visibilityProperty: true }),
              blocked: !!settings.closest('[inert]'),
              mainInert: document.querySelector('.main-content').inert,
            };`);
          assert.deepEqual(menu, {
            expanded: compact ? String(open) : null, visible: !compact || open, blocked: compact && !open, mainInert: open,
          });
        };
        await checkMenu(false);
        if (compact) {
          await click('button.nav-toggle', 'Menú');
          await checkMenu(true);
        }
        await checkpoint('navegacion', '.navigation');
        await click('.rail-item', 'Ajustes');
        await waitUntil(() => execute('return document.querySelector("#settings-title")?.innerText === "Ajustes"'), driver, text);
        await checkMenu(false);
        await checkpoint('ajustes', '.main-content .settings');
        await click('.settings nav button', 'Bots y permisos');
        const teamRow = '.settings button[data-target="team"]';
        await waitUntil(() => execute('return !!document.querySelector(arguments[0])', [teamRow]), driver, text);
        assert.match(await text(), /Por ahora solo está Coordi/);
        await checkpoint('bots-y-permisos', teamRow);
        await click(teamRow, 'Preparar el equipo');
        const proposal = '.card:has([data-proposal="writer"])';
        await waitUntil(() => execute('return document.querySelector(arguments[0])?.innerText.includes("IA sugerida: Claude Code") ?? false', [proposal]), driver, text);
        assert.match(await text(), /Ajustes · Bots y permisos/);
        await execute('document.querySelector(arguments[0]).scrollIntoView({ block: "nearest" })', [proposal]);
        await checkpoint('propuesta', proposal);
        await click('.card button', 'Añadir Redactor al equipo');
        await waitUntil(async () => (await text()).includes('Ya está en tu equipo'), driver, text);
        await checkpoint('alta', '.card:has([data-bot="bot-redactor"])');
        await click('button', 'Continuar al chat');
        await waitUntil(async () => (await text()).includes('puedo repartir el trabajo con el equipo'), driver, text);
        assert.match(await text(), /¡Hola! Soy Coordi\./);
        assert.deepEqual(await journey('sent'), []);
        await checkpoint('general', '.welcome');
      }
      if (scenario !== 'recorrido') {
        await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
        const input = await command('POST', '/element', { using: 'css selector', value: '#msg' });
        await command('POST', `/element/${input[ELEMENT]}/value`, { text: REQUEST });
        await click('form button[type="submit"]', 'Enviar');
        await waitUntil(async () => (await dispatchLine())?.text.includes('En curso') || null, driver, text);
        if (continuous) {
          const ask = 'pregunta-asistentes';
          assert.match((await dispatchLine()).visible, /Coordi → Redactor · Resumir la reunión de ayer/);
          await checkpoint('encargo', '.dispatch-msg');
          await click('#right-panel-toggle', 'Panel del bot');
          await click('#right-panel [role="tab"]', 'Te necesita');
          await journey('askOther()');
          await waitUntil(() => item('pregunta-sala'), driver, attentionPanel);
          await journey('askOffline()');
          await click('#right-panel button', 'Responder ahora');
          const question = await waitUntil(async () => {
            const value = await item(ask);
            return value?.selected && value.focused ? value : null;
          }, driver, attentionPanel);
          assert.equal(question.title, '«Redactor»: ¿Incluyo la lista de asistentes?');
          assert.ok(question.fits && question.inView);
          assert.equal(await calls(), 0);
          await checkpoint('pregunta', '#right-panel section.inbox');
          await click(`#right-panel li[data-attention-key="question:${ask}"] .actions button`, '1 Sí');
          await waitUntil(async () => (await nowPanel())?.includes('Redactor trabaja en') && !(await item(ask)) || null, driver, attentionPanel);
          assert.ok(await item('pregunta-sala'));
          await checkpoint('respuesta', '#right-panel section.inbox');
          if (scenario === 'continua-corte') {
            // La cabecera de «Te necesita» con el aviso de corte (#760): «Avisos» cabe entero en
            // su botón, el botón dentro del panel y el aviso sigue a la vista.
            const headerFits = async (offline: boolean, step: string) => {
              const header = await execute(`
                const panel = document.querySelector('#right-panel');
                const inbox = panel.querySelector('section.inbox');
                // «Avisos» va dentro de su contenedor de cabecera desde #1193 (limpiar y deshacer van a su lado).
                const button = [...inbox.querySelectorAll(':scope > header button')].find((b) => b.textContent.trim() === 'Avisos');
                const sub = inbox.querySelector(':scope > header p.sub[role="status"]');
                const p = panel.getBoundingClientRect(), b = button.getBoundingClientRect(), s = sub.getBoundingClientRect();
                return {
                  textFits: button.scrollWidth <= button.clientWidth + 1,
                  buttonInPanel: b.left >= p.left - 1 && b.right <= p.right + 1,
                  noPanelScroll: inbox.scrollWidth <= inbox.clientWidth + 1,
                  subVisible: sub.checkVisibility({ visibilityProperty: true }) && s.width > 0 && s.height > 0
                    && s.right <= p.right + 1 && sub.scrollHeight <= sub.clientHeight + 1,
                  offline: sub.textContent.includes('Sin conexión con omabotd'),
                };`);
              assert.deepEqual(header, { textFits: true, buttonInPanel: true, noPanelScroll: true, subVisible: true, offline },
                `cabecera de «Te necesita» ${step}`);
            };
            await headerFits(false, 'antes del corte');
            // Redactor entrega con la conexión cortada: ningún evento del fin llega a la app.
            assert.equal(await execute('return window.__journey.cut().then(() => true)'), true);
            await waitUntil(async () => (await nowPanel())?.includes('Sin conexión con omabotd') || null, driver, nowPanel);
            assert.equal(await finish(), true);
            await settle();
            // Durante el corte no aparece nada del fin: ni aviso, ni «Terminado», ni informe.
            const during = await execute(`return {
              notice: document.querySelector('.main-content').innerText.includes('Redactor ha terminado'),
              // El informe, aunque llegue en un mensaje suelto sin el prefijo del aviso.
              reportInChat: [...document.querySelectorAll('.bubble.bot')].some((b) => b.textContent.includes('acuerdos, responsables y próxima reunión el jueves')),
              state: document.querySelector('.dispatch-state')?.textContent.replace(/\\s+/g, ' ').trim() ?? null,
              report: [...document.querySelectorAll('#right-panel button')].some((b) => b.textContent.trim() === 'Ver el informe en Tareas'),
              result: !!document.querySelector('.tasks aside .result .rtext') };`);
            assert.deepEqual({ ...during, state: /Terminado/.test(during.state ?? '') },
              { notice: false, reportInChat: false, state: false, report: false, result: false }, 'el fin aparece antes de reconectar');
            assert.doesNotMatch((await counters()).footer ?? '', /resultado/, 'el pie cuenta el resultado antes de reconectar');
            await checkpoint('corte', '#right-panel');
            await headerFits(true, 'durante el corte');
            // Al reconectar, la lectura trae la entrega una sola vez.
            assert.equal(await execute('return window.__journey.reconnect().then(() => true)'), true);
            await waitUntil(async () => (await nowPanel())?.includes('Redactor entregó') || null, driver, nowPanel);
            await waitUntil(async () => (await text()).includes('Redactor ha terminado') || null, driver, text);
            await waitUntil(async () => (await dispatchLine())?.text.includes('Terminado') || null, driver, dispatchLine);
            assert.deepEqual(await execute(`return {
              notices: [...document.querySelectorAll('.bubble.bot')].filter((b) => b.textContent.includes('Redactor ha terminado')).length,
              reports: [...document.querySelectorAll('.bubble.bot')].filter((b) => b.textContent.includes('acuerdos, responsables y próxima reunión el jueves')).length,
              dispatches: document.querySelectorAll('.dispatch-msg').length,
              reportButtons: [...document.querySelectorAll('#right-panel button')].filter((b) => b.textContent.trim() === 'Ver el informe en Tareas').length };`),
            { notices: 1, reports: 1, dispatches: 1, reportButtons: 1 }, 'la entrega se repite al reconectar');
            await headerFits(false, 'al reconectar');
            await checkpoint('reconexion', '#right-panel');
          } else {
            assert.equal(await finish(), true);
          }
          await click('#right-panel button', 'Ver el informe en Tareas');
          const result = await waitUntil(() => execute('return document.querySelector(".tasks aside .result:has(.rtext)")?.innerText ?? null'), driver, text);
          assert.match(result, /Resultado[\s\S]*Redactor · Terminado[\s\S]*acuerdos, responsables y próxima reunión el jueves/i);
          assert.equal(result.split('acuerdos, responsables').length - 1, 1, 'el informe sale más de una vez en Resultado');
          await checkpoint('resultado', '.tasks aside .result');
          assert.equal(await execute(`
            const report = document.querySelector('.tasks aside .result .rtext');
            const r = report.getBoundingClientRect();
            return report.checkVisibility({ visibilityProperty: true }) && r.top >= 0 && r.bottom <= innerHeight + 1
              && report.scrollWidth <= report.clientWidth + 1 && report.scrollHeight <= report.clientHeight + 1;
          `), true, 'el informe breve de Redactor cabe en la ventana');
          assert.deepEqual(await journey('team'), [{ name: 'Coordi', engine: 'claude' }, { name: 'Redactor', engine: 'claude' }]);
          assert.deepEqual(await journey('requests.filter(r => ["update_bot", "create_bot", "answer_question"].includes(r))'),
            ['update_bot', 'create_bot', 'answer_question']);
          assert.deepEqual(await journey('sent'), [{ channel: 'canal-coordi', text: REQUEST, attachments: [] }]);
          assert.deepEqual(await journey('answers'), [{ id: ask, answer: 'Sí' }]);
          return;
        }
        // Abiertas: la agenda pendiente, las actas asignadas, la portada en revisión y el encargo.
        assert.equal((await counters()).badge, 4);
        if (scenario === 'primera-pregunta') {
          await firstQuestion();
          assert.deepEqual(problems, [], 'obstáculos de la primera pregunta');
          return;
        }
        if (scenario === 'primer-permiso' || scenario === 'permisos-agrupados' || scenario === 'contador-reiniciado') {
          await firstPermission();
          assert.deepEqual(problems, [], 'obstáculos de la primera petición de permiso');
          return;
        }
        if (scenario === 'primer-fallo') {
          await firstFailure();
          assert.deepEqual(problems, [], 'obstáculos del primer encargo fallido');
          return;
        }
        if (scenario === 'reconexion') {
          // Ningún evento del fin llega a la app: solo la lectura al reconectar.
          const offline = await command('POST', '/execute/async', {
            script: 'const done = arguments[arguments.length - 1]; window.__journey.finishOffline().then(() => done(true), (e) => done(String(e)));', args: [],
          });
          assert.equal(offline, true);
        } else {
          await finish();
        }
        await waitUntil(async () => (await text()).includes('Redactor ha terminado') || null, driver, text);
        await waitUntil(async () => {
          const value = await counters();
          return value.footer?.includes('resultado') && !value.footer.includes('trabajando') ? value : null;
        }, driver, counters);
        // Terminado sin verse: ya no está abierta; queda una acción real, revisar su resultado. Las
        // otras tres siguen contando.
        assert.deepEqual(await indicators('pie-resultado-por-revisar'), {
          footer: 'Conectado · 1 resultado por revisar · 3 tareas abiertas', badge: 4,
          label: 'Tareas: 4 pendientes, 1 con resultado por revisar', seen: true,
        });
        assert.equal((await dispatchLine()).text, 'Redactor · Resumir la reunión de ayer · Terminado · 01:06');
        // El panel lo cuenta igual (también tras reconectar): quién entregó y dónde ver el informe.
        await click('#right-panel-toggle', 'Panel del bot');
        await click('#right-panel [role="tab"]', 'Te necesita');
        const panelResult = await waitUntil(async () => {
          const value = await nowPanel();
          return value?.includes('Redactor entregó') && value.includes('Terminó 2 turnos · el último, ') ? value : null;
        }, driver, nowPanel);
        await capture('panel-informe-por-revisar');
        assert.match(panelResult, /Redactor entregó «Resumir la reunión de ayer»: el informe está por revisar\.\s*Ver el informe en Tareas/);
        assert.equal(panelResult.includes('trabaja en'), false, 'el encargo entregado no sigue «trabajando» en el panel');
        assert.equal(panelResult.includes('Redactor ha terminado'), false, 'el panel no repite el aviso del chat');
        await click('#right-panel button', 'Plegar panel derecho');
        // En Tareas, sin abrirla: en «Terminada» y por revisar, sin CI.
        const delivered = () => execute(`
          const article = document.getElementById('task-title-tarea-resumen')?.closest('article');
          const section = article?.closest('.col');
          if (!article || !section) return null;
          const r = article.getBoundingClientRect();
          return { column: section.querySelector('summary')?.id.replace('-summary', '') ?? section.querySelector('h2')?.id, heading: section.querySelector('summary, h2').textContent.replace(/\\s+/g, ' ').trim(),
            label: article.querySelector('.state')?.textContent.trim(),
            ci: [...article.querySelectorAll('span')].some((s) => s.textContent.trim().startsWith('Comprobaciones ·')),
            visible: r.height > 0 && r.top >= 0 && r.bottom <= innerHeight + 1 && r.left >= 0 && r.right <= innerWidth + 1 };`);
        if (width < 720) await click('button.nav-toggle', 'Menú');
        await click('.rail-item', 'Tareas');
        await waitUntil(() => execute(`return document.getElementById('tasks-done-summary') || null`), driver, text);
        await execute(`if (!document.getElementById('tasks-done-summary').parentElement.open) document.getElementById('tasks-done-summary').click()`);
        const pending = await waitUntil(delivered, driver, text);
        await capture('tareas-por-revisar');
        assert.deepEqual({ ...pending, visible: undefined }, { column: 'tasks-done', heading: 'Terminada 1 · 1 por revisar',
          label: 'informe por revisar', ci: false, visible: undefined });
        if (width < 720) await click('button.nav-toggle', 'Menú');
        await click('.foot button', 'Conectado · 1 resultado por revisar');
        const opened = await waitUntil(() => execute(`return document.querySelector('.tasks aside .result')?.innerText.trim() ?? null`), driver, text);
        assert.match(opened, /Redactor · Terminado[\s\S]*01:06[\s\S]*He dejado el resumen/);
        // Abierta, la sección lo da por visto y la tarjeta seguida está a la vista.
        const seenCard = await waitUntil(async () => {
          const value = await delivered();
          return value?.label === 'informe visto' ? value : null;
        }, driver, delivered);
        assert.equal(seenCard.heading, 'Terminada 1');
        assert.equal(seenCard.visible, true, 'la tarjeta seguida se ve sin desplazar');
        await waitUntil(async () => (await counters()).badge === 3 || null, driver, counters);
        // Visto el resultado, quedan las otras tres con su recuento.
        assert.deepEqual(await indicators('pie-revisado'), {
          footer: 'Conectado · 3 tareas abiertas', badge: 3, label: 'Tareas: 3 pendientes', seen: true,
        });
        // De vuelta en el chat: «Terminado» y el pie y el globo pintados ya no lo cuentan.
        await click('.tasks aside button', 'Abrir el chat de Coordi');
        await waitUntil(async () => (await dispatchLine())?.text.includes('Terminado') || null, driver, text);
        assert.equal((await dispatchLine()).text, 'Redactor · Resumir la reunión de ayer · Terminado · 01:06');
        assert.deepEqual(await indicators('chat-tras-revisar'), {
          footer: 'Conectado · 3 tareas abiertas', badge: 3, label: 'Tareas: 3 pendientes', seen: true,
        });
        return;
      }
      // 1. Equipo preparado: se puede ir al chat sin repositorio.
      await waitUntil(async () => (await text()).includes('Continuar al chat') || null, driver, text);
      assert.match(await text(), /sin configurar un repositorio/);
      await capture('equipo');
      await click('button', 'Continuar al chat');

      // 2. Chat con Coordi: escribe y envía el encargo.
      await waitUntil(() => execute('return !!document.querySelector("#msg")'), driver, text);
      await capture('chat-vacio');
      const input = await command('POST', '/element', { using: 'css selector', value: '#msg' });
      await command('POST', `/element/${input[ELEMENT]}/value`, { text: REQUEST });
      await click('form button[type="submit"]', 'Enviar');
      const sent = await waitUntil(() => execute('return window.__journey.sent.length ? window.__journey.sent : null'), driver,
        () => execute('return { msg: document.querySelector("#msg")?.value, requests: window.__journey.requests.slice(-8), text: document.querySelector(".main-content").innerText.slice(-400) }'));
      assert.deepEqual(sent, [{ channel: 'canal-coordi', text: REQUEST, attachments: [] }]);

      // 3. Quién lo recibe: la ruta del encargo dice de quién a quién y en qué estado.
      const route = await waitUntil(dispatchLine, driver, text);
      // Lo visible: tipo, origen, destino, un solo título y estado.
      assert.match(route.visible, /^encargo Coordi → Redactor · Resumir la reunión de ayer · En curso/i);
      assert.equal(route.titles, 1, 'un solo título visible en la tarjeta');
      // Lo accesible, por separado: la ruta en el nombre y el estado como anuncio vivo.
      assert.equal(route.label, 'Coordi encarga la tarea a Redactor: Resumir la reunión de ayer. Abrir la actividad de la tarea.');
      assert.equal(route.live, true, 'el estado se anuncia al cambiar');
      assert.equal(route.text, 'Redactor · Resumir la reunión de ayer · En curso');
      assert.equal(route.fits, true, 'la ruta del encargo cabe en la ventana');
      assert.equal(await execute('return document.querySelector("#msg").value'), '', 'el compositor queda vacío tras enviar');
      await waitUntil(() => execute(`return [...document.querySelectorAll('.bubble.bot')].at(-1)?.textContent.includes('Puedes seguirlo') || null`), driver, text);
      await capture('encargo-en-chat');
      // El nombre de quien responde se lee entero y el aviso de Coordi no deja Markdown a la vista.
      const header = await execute(`const h1 = document.querySelector('header h1');
        const bubble = [...document.querySelectorAll('.bubble.bot')].at(-1);
        return { cut: h1.scrollWidth > h1.clientWidth + 1, bold: bubble?.querySelector('strong')?.textContent ?? null,
          raw: bubble?.textContent.includes('**') ?? null };`);
      expect(!header.cut, 'el nombre de Coordi se corta en la cabecera del chat');
      expect(header.bold === 'Redactor' && !header.raw, 'el aviso de Coordi muestra «**Redactor**» sin formato');

      // Panel del bot con «Te necesita» y la actividad del equipo abiertos sobre el chat.
      const openNow = async () => {
        await click('#right-panel-toggle', 'Panel del bot');
        await click('#right-panel [role="tab"]', 'Te necesita');
      };
      await openNow();
      const panel = await waitUntil(() => execute(`
        const aside = document.getElementById('right-panel');
        const button = [...aside.querySelectorAll('button')].find((b) => b.textContent.includes('Ver actividad de Redactor'));
        // Entra deslizándose: se mide cuando ha llegado.
        if (!button || aside.getAnimations().some((a) => a.playState === 'running')) return null;
        const r = aside.getBoundingClientRect();
        return { inside: r.left >= 0 && r.right <= innerWidth + 1, text: button.textContent.trim().replace(/\\s+/g, ' ') };`), driver, text);
      assert.equal(panel.inside, true, 'el panel cabe en la ventana');
      assert.match(panel.text, /Ver actividad de Redactor · /);
      // «Ahora mismo» en General: quién trabaja en el encargo, dónde seguirlo y los turnos de Coordi
      // en este canal (una línea por turno terminado, no inicio y fin), sin repetir los mensajes del
      // chat; ni lo de Redactor en su canal ni lo de Coordi en otro. «Te necesita» dice el vacío una
      // vez y sin lista vacía.
      const general = await waitUntil(async () => {
        const value = await nowPanel();
        return value?.includes('Terminó un turno') ? value : null;
      }, driver, nowPanel);
      await capture('panel-actividad');
      assert.match(general, /^Redactor trabaja en «Resumir la reunión de ayer»\.\s*Seguir en Tareas\s*Terminó un turno · 01:00$/);
      for (const foreign of ['Se lo encargo', REQUEST, 'otro canal', 'Empiezo con el resumen', 'leer_notas', 'Sin datos']) {
        assert.equal(general.includes(foreign), false, `«Ahora mismo» de General enseña «${foreign}»`);
      }
      assert.deepEqual(await attentionPanel(), { text: 'Te necesita Nada pendiente. Avisos', lists: 0, emptyLists: 0, numbered: 0 },
        '«Te necesita» con un solo vacío, sin lista vacía ni lista numerada');
      // Una petición real sí se ve, con su lista; al contestarla vuelve el vacío único.
      await execute('return window.__journey.ask(true)');
      const asked = await waitUntil(async () => {
        const value = await attentionPanel();
        return value.text.includes('¿Incluyo la lista de asistentes?') ? value : null;
      }, driver, attentionPanel);
      await capture('panel-peticion');
      assert.equal(asked.lists, 1);
      assert.match(asked.text, /Te necesita 1 cosa pendiente Avisos/);
      // La petición se lee entera en el panel: ni cortada con «…» ni fuera de la ventana.
      assert.deepEqual(await execute(`
        const title = document.querySelector('#right-panel li[data-attention-key="question:pregunta-asistentes"] .title');
        if (!title) return null;
        const r = title.getBoundingClientRect();
        return { text: title.textContent.trim(), fits: title.scrollWidth <= title.clientWidth + 1 && r.left >= 0 && r.right <= innerWidth + 1 };`),
      { text: '«Redactor»: ¿Incluyo la lista de asistentes?', fits: true });
      assert.equal(asked.text.includes('Nada pendiente'), false, 'con una petición no se dice que no hay nada');
      await execute('return window.__journey.ask(false)');
      await waitUntil(async () => (await attentionPanel()).text === 'Te necesita Nada pendiente. Avisos' || null, driver, attentionPanel);
      // Error al leer: lo dice y deja reintentar; el encargo sigue a la vista.
      await execute('window.__journey.failTimeline(true)');
      await click('#right-panel [role="tab"]', 'El bot');
      await click('#right-panel [role="tab"]', 'Te necesita');
      const failed = await waitUntil(async () => {
        const value = await nowPanel();
        return value?.includes('No se pudo leer la actividad de Coordi') ? value : null;
      }, driver, nowPanel);
      await capture('panel-actividad-error');
      assert.match(failed, /Redactor trabaja en «Resumir la reunión de ayer»/);
      assert.match(failed, /Reintentar/);
      await execute('window.__journey.failTimeline(false)');
      await click('#right-panel button', 'Reintentar');
      await waitUntil(async () => (await nowPanel())?.includes('Terminó un turno') || null, driver, nowPanel);
      // Sin conexión no se confunde con un canal sin actividad; al reconectar vuelve todo.
      await execute('return window.__journey.connection("disconnected")');
      const offline = await waitUntil(async () => {
        const value = await nowPanel();
        return value?.includes('Sin conexión con omabotd') ? value : null;
      }, driver, nowPanel);
      await capture('panel-sin-conexion');
      assert.equal(offline.includes('Terminó') || offline.includes('Redactor trabaja'), false, 'sin conexión no se enseñan datos viejos');
      await execute('return window.__journey.connection("connected")');
      const back = await waitUntil(async () => {
        const value = await nowPanel();
        return value?.includes('Terminó un turno') && value.includes('Redactor trabaja') ? value : null;
      }, driver, nowPanel);
      assert.equal(back.includes('otro canal'), false);
      // Cambio de canal: el chat de Redactor enseña lo suyo y no lo de Coordi en General. En ancho,
      // con el panel abierto; en estrecho el panel tapa la barra y se vuelve a abrir.
      const narrow = width < 720;
      const openChannel = async (name: string) => {
        if (narrow) {
          await click('#right-panel button', 'Plegar panel derecho');
          await click('button.nav-toggle', 'Menú');
        }
        await click('button.item.bot', name);
        if (narrow) await openNow();
      };
      await openChannel('Redactor');
      const redactorNow = await waitUntil(async () => {
        const value = await nowPanel();
        return value?.includes('Turno en curso · desde 01:00') ? value : null;
      }, driver, nowPanel);
      await capture('panel-actividad-redactor');
      // Su turno sigue abierto: en curso, no terminado; ni sus mensajes ni los de Coordi.
      for (const foreign of ['Terminó', 'Empiezo con el resumen', 'leer_notas', 'Se lo encargo', REQUEST, 'otro canal']) {
        assert.equal(redactorNow.includes(foreign), false, `«Ahora mismo» de Redactor enseña «${foreign}»`);
      }
      await openChannel('Coordi');
      await waitUntil(async () => (await nowPanel())?.includes('Terminó un turno') || null, driver, nowPanel);

      // 4. Seguir en Tareas desde el botón del panel: abre Tareas con el encargo elegido.
      await click('#right-panel button', 'Seguir en Tareas');
      const view = await waitUntil(() => execute(`const v = window.__journey.view(); return v.kind === 'tasks' ? v : null;`), driver, text);
      assert.equal(view.taskId, 'tarea-resumen', '«Seguir en Tareas» abre el encargo del panel');
      const card = () => execute(`
        const title = document.getElementById('task-title-tarea-resumen');
        const article = title?.closest('article');
        const aside = document.querySelector('.tasks aside');
        if (!article || !aside) return null;
        const inView = (el) => { const r = el.getBoundingClientRect(); return r.height > 0 && r.top >= 0 && r.bottom <= innerHeight + 1 && r.left >= 0 && r.right <= innerWidth + 1; };
        const section = article.closest('.col');
        return {
          column: section?.querySelector('summary')?.id.replace('-summary', '') ?? section?.querySelector('h2')?.id ?? null,
          heading: section?.querySelector('summary, h2')?.textContent.replace(/\\s+/g, ' ').trim() ?? null,
          ci: [...article.querySelectorAll('span')].some((s) => s.textContent.trim().startsWith('Comprobaciones ·')),
          label: article.querySelector('.state')?.textContent.trim(),
          who: article.querySelector('.who')?.textContent.trim(),
          result: aside.querySelector('.result')?.innerText.trim() ?? null,
          resultVisible: !!aside.querySelector('.result') && inView(aside.querySelector('.result')),
          asideTitle: aside.querySelector('.atitle')?.textContent.trim(),
          asideVisible: inView(aside.querySelector('.ahead')),
          // Estado y título dentro del tablero, que tiene su propio desplazamiento.
          cardVisible: inView(title) && (() => { const a = article.getBoundingClientRect(); const t = title.getBoundingClientRect();
            const b = document.querySelector('.board').getBoundingClientRect(); return a.top >= b.top - 1 && t.bottom <= b.bottom + 1; })(),
          horizontal: document.documentElement.scrollWidth > innerWidth + 1,
        };`);
      const following = await waitUntil(async () => {
        const value = await card();
        return value?.label === 'en curso' ? value : null;
      }, driver, card);
      await capture('tareas-en-curso');
      assert.equal(following.who, 'Redactor');
      assert.equal(following.column, 'tasks-doing');
      assert.equal(following.ci, false, 'sin PR no se muestra «Comprobaciones del servidor · Sin datos»');
      assert.equal(following.asideTitle, 'Resumir la reunión de ayer');
      expect(following.asideVisible, 'la actividad de la tarea no se ve sin desplazar');
      expect(following.cardVisible, 'el estado y el título de la tarjeta seguida no se ven sin desplazar');
      expect(!following.horizontal, 'hay desplazamiento lateral en Tareas');
      expect((await counters()).badge === 4, 'el globo de Tareas no cuenta las cuatro tareas abiertas');

      // 5. Resultado: el informe aparece en la tarea, sin recargar.
      await execute('window.__sinRecargar = true');
      await finish();
      await waitUntil(() => execute(`return document.getElementById('task-title-tarea-resumen')
        ?.closest('article')?.querySelector('.note')?.textContent.includes('Resumen entregado') || null`), driver, card);
      await capture('tareas-resultado');
      const finished = await card();
      // Entregada sin PR: pasa a «Terminada»; seguida y abierta, ya está vista.
      expect(finished.column === 'tasks-done' && finished.heading === 'Terminada 1',
        `la tarjeta está en «${finished.heading}» aunque Redactor ya entregó`);
      expect(finished.label === 'informe visto', `la tarjeta dice «${finished.label}» aunque Redactor ya entregó`);
      expect(!finished.ci, 'sin PR se muestra la CI');
      expect(/Redactor · Terminado[\s\S]*He dejado el resumen/.test(finished.result ?? ''), 'el informe de Redactor no aparece en la tarea');
      expect(finished.asideVisible && finished.resultVisible, 'el resultado no se ve sin desplazar');
      expect(!finished.horizontal, 'hay desplazamiento lateral con el resultado');
      expect(/Terminado · [^\n]*01:06/.test(finished.result ?? ''), `el resultado no da la hora de fin en 24 h: «${finished.result}»`);
      assert.equal(await execute('return window.__sinRecargar === true'), true, 'sin recargar la página');
      // Al terminar, con el resultado a la vista, el encargo deja de contar; las otras tres siguen.
      const atFinish = await indicators('pie-al-terminar');
      expect(atFinish.footer === 'Conectado · 3 tareas abiertas' && atFinish.badge === 3 && atFinish.seen,
        `al terminar, el pie dice «${atFinish.footer}» y el globo ${atFinish.badge}`);

      // 6. Y vuelve al chat: el aviso de Coordi y el encargo «Terminado» siguen allí.
      if (finished.result) {
        await click('.tasks aside button', 'Abrir el chat de Coordi');
        const chat = await waitUntil(() => execute(`
          const state = document.querySelector('.dispatch-state')?.textContent.replace(/\\s+/g, ' ').trim();
          return state?.includes('Terminado') ? { state, text: document.querySelector('.main-content').innerText } : null;`), driver, text);
        assert.match(chat.text, /Redactor ha terminado/);
        await capture('chat-resultado');
        // Una línea: quién, qué y estado con la hora en 24 h; el título no se repite y cabe.
        const line = await dispatchLine();
        expect(line.text === 'Redactor · Resumir la reunión de ayer · Terminado · 01:06', `la tarjeta del encargo dice «${line.text}»`);
        expect(line.titles === 1, `el título sale ${line.titles} veces en la tarjeta del encargo`);
        expect(line.fits, 'la tarjeta del encargo se sale de la ventana');
        // Ya visto el resultado, el encargo no cuenta como abierto; las otras tres sí.
        // A 1280 la captura anterior ya enseña el pie y el globo; a 480 se abre el menú.
        assert.deepEqual(await indicators(width < 720 ? 'pie-en-chat' : undefined), {
          footer: 'Conectado · 3 tareas abiertas', badge: 3, label: 'Tareas: 3 pendientes', seen: true,
        }, 'tras ver el resultado y volver al chat, el encargo no cuenta en el pie ni en el globo');

        // 7. Reabre Tareas y lee el informe persistido de cada ID, sin mezclar encargos.
        const otherReport = 'He revisado la portada: dos erratas corregidas.';
        const targetReport = 'He dejado el resumen en tres puntos: acuerdos, responsables y próxima reunión el jueves.';
        const readCount = async () => Number(await journey('requests.filter(r => r === "list_dispatches").length'));
        const selectedResult = (taskId: string, report: string, foreign: string) => execute(`
          const [taskId, report, foreign] = arguments;
          const view = window.__journey.view();
          const title = document.getElementById('task-title-' + taskId);
          const card = title?.closest('article');
          const results = [...document.querySelectorAll('.tasks aside .result .rtext')].map((el) => el.innerText.trim());
          return {
            selected: view.kind === 'tasks' && view.taskId === taskId,
            cardCount: document.querySelectorAll('#task-title-' + taskId).length,
            title: title?.textContent.trim() ?? null,
            column: card?.closest('.col')?.querySelector('summary')?.id.replace('-summary', '') ?? card?.closest('.col')?.querySelector('h2')?.id ?? null,
            state: card?.querySelector('.state')?.textContent.trim() ?? null,
            resultCount: results.length,
            matchingReports: results.join('\\n').split(report).length - 1,
            crossedReport: results.join('\\n').includes(foreign),
          };`, [taskId, report, foreign]);

        await journey('finishOther()');
        const beforeOtherRead = await readCount();
        await journey('openTask("tarea-web")');
        await waitUntil(() => execute(`const v = window.__journey.view(); return v.kind === 'tasks' && v.taskId === 'tarea-web' || null;`), driver, text);
        await waitUntil(async () => (await readCount()) > beforeOtherRead || null, driver);
        await waitUntil(() => execute(`return document.querySelector('.tasks aside .result .rtext')?.innerText.includes(arguments[0]) || null;`, [otherReport]), driver, text);
        const reopenedOther = await selectedResult('tarea-web', otherReport, targetReport);
        assert.deepEqual(reopenedOther, {
          selected: true, cardCount: 1, title: 'Revisar el texto de la portada', column: 'tasks-doing',
          state: 'en revisión', resultCount: 1, matchingReports: 1, crossedReport: false,
        }, 'al reabrir el encargo de portada se recupera solo su tarjeta, estado e informe');
        await capture('tareas-recuperadas-portada');

        const beforeTargetRead = await readCount();
        await journey('openTask("tarea-resumen")');
        await waitUntil(() => execute(`const v = window.__journey.view(); return v.kind === 'tasks' && v.taskId === 'tarea-resumen' || null;`), driver, text);
        await waitUntil(async () => (await readCount()) > beforeTargetRead || null, driver);
        await waitUntil(() => execute(`return document.querySelector('.tasks aside .result .rtext')?.innerText.includes(arguments[0]) || null;`, [targetReport]), driver, text);
        const reopenedTarget = await selectedResult('tarea-resumen', targetReport, otherReport);
        assert.deepEqual(reopenedTarget, {
          selected: true, cardCount: 1, title: 'Resumir la reunión de ayer', column: 'tasks-done',
          state: 'informe visto', resultCount: 1, matchingReports: 1, crossedReport: false,
        }, 'al volver a abrir el primer encargo se recupera solo su tarjeta, estado e informe');
        await capture('tareas-recuperadas-primer-encargo');
      }
      assert.deepEqual(problems, [], 'obstáculos del recorrido');

      // 7. Recupera la entrega oculta por la búsqueda y el tipo de fichero.
      await execute(`
        return import('/e2e/library-first-delivery.ts').then(async ({ checkFirstDelivery }) => {
          const target = document.body.appendChild(document.createElement('div'));
          try {
            await checkFirstDelivery(target);
          } finally {
            target.remove();
          }
        });
      `);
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
}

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

async function waitUntil<T>(
  probe: () => Promise<T | false | null>,
  process?: ReturnType<typeof spawn>,
  diagnose?: () => Promise<unknown>,
): Promise<T> {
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
  const detail = diagnose ? await diagnose().then((d) => JSON.stringify(d), () => 'sin diagnóstico') : '';
  throw new Error(`Se agotó la espera${lastError ? `: ${lastError}` : ''}${detail ? ` · ${detail}` : ''}`);
}
