// Descarte y limpieza de avisos en «Te necesita» (#1193, corte 2), en navegador real con WebDriver:
// teclado (Intro sobre «Descartar», foco tras quitar), «Limpiar avisos (N)» y «Deshacer», la vista a
// 1280 y 480 px, y un daemon anterior que no conoce las peticiones (el aviso se queda y se dice).
// Requiere chromium y chromedriver; si faltan, la prueba se salta. Con
// OMABOT_INBOX_DISMISS_CAPTURES=<carpeta> guarda una captura por paso para el PR.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { createServer as createNetServer, type AddressInfo } from 'node:net';
import path from 'node:path';
import { test } from 'node:test';
import { createServer } from './vite-server.ts';

const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const KEYS = {
  question: 'question:q1',
  error: 'error:bot-galeria',
  failed: 'task_failed:tarea-galeria:1:1',
  disk: 'disk_low',
  pr: 'pr_ready:tarea-galeria:abc1234',
  proposal: 'proposal:r1',
} as const;
const ALL = [KEYS.question, KEYS.error, KEYS.failed, KEYS.disk, KEYS.pr, KEYS.proposal];

test('Te necesita: descartar y limpiar avisos por teclado, a 1280 y 480 px, y con un daemon anterior', { timeout: 300_000 }, async (t) => {
  if (spawnSync('chromedriver', ['--version'], { stdio: 'ignore' }).status !== 0
    || spawnSync('chromium', ['--version'], { stdio: 'ignore' }).status !== 0) {
    t.skip('Chromium y ChromeDriver no están instalados');
    return;
  }
  const captures = process.env.OMABOT_INBOX_DISMISS_CAPTURES;
  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  let driver: ReturnType<typeof spawn> | undefined;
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

    /** Una página en una sesión nueva (almacenamiento limpio) con el ancho dado. */
    const session = async (width: number, height: number) => {
      const created = await wd('POST', '/session', {
        capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
          args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--hide-scrollbars', `--window-size=${width},${height}`],
        } } },
      });
      const id = created.sessionId as string;
      const command = (method: string, route: string, body?: unknown) => wd(method, `/session/${id}${route}`, body);
      await command('POST', '/goog/cdp/execute', {
        cmd: 'Emulation.setDeviceMetricsOverride', params: { width, height, deviceScaleFactor: 1, mobile: false },
      });
      const execute = <T = any>(script: string, args: unknown[] = []): Promise<T> => command('POST', '/execute/sync', { script, args });
      const find = async (css: string): Promise<string | null> => {
        try {
          const found = await command('POST', '/element', { using: 'css selector', value: css });
          return found[ELEMENT] as string;
        } catch {
          return null;
        }
      };
      const must = async (css: string): Promise<string> => {
        const found = await find(css);
        assert.ok(found, `no está en pantalla: ${css}`);
        return found;
      };
      const click = async (css: string) => command('POST', `/element/${await must(css)}/click`, {});
      /** Pulsa un botón de la cabecera por el principio de su texto («Limpiar», «Deshacer»). */
      const clickHeader = async (label: string) => {
        const found = await command('POST', '/element', {
          using: 'xpath',
          value: `//section[contains(@class,"inbox")]//header//button[starts-with(normalize-space(.), "${label}")]`,
        });
        await command('POST', `/element/${found[ELEMENT] as string}/click`, {});
      };
      /** Espera a que `fn` (un script de la página) dé algo distinto de null o false. */
      const until = async <T>(fn: () => Promise<T | null | false>, label: string): Promise<T> => {
        const deadline = Date.now() + 15_000;
        for (;;) {
          const value = await fn();
          if (value) return value;
          if (Date.now() > deadline) throw new Error(`tiempo agotado: ${label}`);
          await new Promise((resolve) => setTimeout(resolve, 100));
        }
      };
      const shot = async (name: string) => {
        if (!captures) return;
        const png = await command('GET', '/screenshot');
        await mkdir(captures, { recursive: true });
        await writeFile(path.join(captures, `${name}-${width}.png`), Buffer.from(png, 'base64'));
      };
      const open = async (query = '') => {
        await command('POST', '/url', { url: `http://127.0.0.1:${appPort}/e2e/inbox-dismiss.html${query}` });
        await until(() => execute(`return document.querySelector('ul[aria-label="Pendientes"]') ? true : null`), 'lista de pendientes');
      };
      const visibleKeys = () => execute<string[]>(`return window.__inboxDismiss.visibleKeys()`);
      const headerButtons = () => execute<string[]>(`return [...document.querySelectorAll('section.inbox header button')].map((b) => b.textContent.trim())`);
      const selectCard = (key: string) => execute(`
        const b = document.querySelector('li[data-attention-key="' + arguments[0] + '"] button.main');
        b?.click(); return !!b;`, [key]);
      const buttonsOf = (key: string) => execute<string[]>(`
        const li = document.querySelector('li[data-attention-key="' + arguments[0] + '"]');
        // Todos los botones de la tarjeta: un PR listo trae los suyos fuera de «.actions».
        return [...(li?.querySelectorAll('button') ?? [])].map((b) => b.getAttribute('aria-label') || b.textContent.trim());`, [key]);
      const outcome = () => execute<string>(`return document.querySelector('section.inbox .outcome')?.textContent.trim() ?? ''`);
      const alertText = () => execute<string>(`return document.querySelector('section.inbox [role="alert"]')?.textContent.trim() ?? ''`);
      const focusedCard = () => execute<string | null>(`return document.activeElement?.closest('li[data-attention-key]')?.dataset.attentionKey ?? (document.activeElement?.tagName ?? null)`);
      const focusedText = () => execute<string>(`return document.activeElement?.textContent.trim() ?? ''`);
      const overflow = () => execute<boolean>(`return document.querySelector('section.inbox').scrollWidth > document.querySelector('section.inbox').clientWidth + 1`);
      return { id, command, execute, find, must, click, clickHeader, until, shot, open, visibleKeys, headerButtons, selectCard, buttonsOf, outcome, alertText, focusedCard, focusedText, overflow, close: () => command('DELETE', '') };
    };

    // 1. 1280 px, daemon actual: teclado, Descartar, foco al siguiente, Limpiar avisos y Deshacer.
    {
      const s = await session(1280, 900);
      try {
        await s.open();
        assert.deepEqual(await s.visibleKeys(), ALL, 'la bandeja trae los seis avisos en el orden del daemon');
        assert.ok((await s.headerButtons()).includes('Limpiar avisos (3)'), 'cuenta solo los tres informativos');
        await s.shot('bandeja');

        // Preguntas, PR listos y propuestas: nunca «Descartar»; las propuestas siguen con «Rechazar».
        for (const key of [KEYS.question, KEYS.pr, KEYS.proposal]) {
          assert.ok(await s.selectCard(key), `se elige ${key}`);
          await s.until(async () => (await s.buttonsOf(key)).length > 0 || null, `acciones de ${key}`);
          const buttons = await s.buttonsOf(key);
          assert.equal(buttons.some((text) => text.startsWith('Descartar')), false, `${key} no tiene Descartar`);
        }
        assert.ok((await s.buttonsOf(KEYS.proposal)).includes('Rechazar'), 'la propuesta conserva Rechazar en la bandeja');

        // Descartar con Intro (teclado real): el aviso sale y el foco pasa al siguiente.
        assert.ok(await s.selectCard(KEYS.error));
        const discard = await s.until(() => s.find(`li[data-attention-key="${KEYS.error}"] button[aria-label^="Descartar: "]`), 'botón Descartar');
        assert.equal(await s.execute<string>(`return document.querySelector('li[data-attention-key="${KEYS.error}"] button[aria-label^="Descartar: "]').getAttribute('aria-label')`),
          'Descartar: Bot caído: no responde desde hace 2 h', 'el nombre accesible incluye el título');
        await s.command('POST', `/element/${discard}/value`, { text: '' });
        await s.until(async () => !(await s.visibleKeys()).includes(KEYS.error) || null, 'el aviso se quita');
        assert.equal(await s.focusedCard(), KEYS.failed, 'el foco pasa al siguiente aviso');
        await s.shot('tras-descartar');

        // Limpiar avisos: quita los informativos que quedan, deja el resto y ofrece Deshacer.
        await s.clickHeader('Limpiar avisos');
        await s.until(async () => (await s.headerButtons()).includes('Deshacer') || null, 'Deshacer');
        assert.deepEqual(await s.visibleKeys(), [KEYS.question, KEYS.pr, KEYS.proposal], 'solo quedan preguntas, PR listos y propuestas');
        assert.ok(!(await s.headerButtons()).some((text) => text.startsWith('Limpiar')), 'sin informativos no hay Limpiar');
        assert.match(await s.outcome(), /2 avisos quitados/);
        assert.equal(await s.focusedCard(), KEYS.pr, 'tras limpiar, el foco va al siguiente aviso que queda');
        await s.shot('tras-limpiar');

        // Deshacer: vuelven solo las claves que quitó la limpieza (el descartado a mano no).
        await s.clickHeader('Deshacer');
        await s.until(async () => (await s.visibleKeys()).includes(KEYS.failed) || null, 'vuelven los avisos');
        assert.deepEqual(await s.visibleKeys(), [KEYS.question, KEYS.failed, KEYS.disk, KEYS.pr, KEYS.proposal]);
        assert.ok((await s.headerButtons()).includes('Limpiar avisos (2)'), 'vuelve a contar los dos que quedan');
        assert.ok(!(await s.visibleKeys()).includes(KEYS.error), 'lo descartado a mano no vuelve');
        await s.shot('tras-deshacer');
        assert.equal(await s.overflow(), false, 'sin desborde a 1280 px');
      } finally {
        await s.close().catch(() => {});
      }
    }

    // 2. 480 px: el resumen y los botones caben; el botón Descartar sigue dentro de la vista.
    {
      const s = await session(480, 800);
      try {
        await s.open();
        assert.equal(await s.overflow(), false, 'sin desborde horizontal a 480 px');
        assert.ok(await s.selectCard(KEYS.error));
        await s.until(async () => (await s.buttonsOf(KEYS.error)).some((text) => text.startsWith('Descartar')) || null, 'Descartar a 480 px');
        const fits = await s.execute<boolean>(`
          const b = document.querySelector('li[data-attention-key="${KEYS.error}"] button[aria-label^="Descartar: "]');
          const r = b.getBoundingClientRect();
          return r.left >= 0 && r.right <= innerWidth + 1;`);
        assert.equal(fits, true, 'Descartar cabe en 480 px');
        await s.shot('480');
      } finally {
        await s.close().catch(() => {});
      }
    }

    // 3. Solo informativos: al limpiarlos todos, el foco va al título «Te necesita».
    {
      const s = await session(1280, 900);
      try {
        await s.open('?solo=informativos');
        await s.clickHeader('Limpiar avisos');
        await s.until(async () => (await s.visibleKeys()).length === 0 || null, 'bandeja vacía');
        await s.until(async () => (await s.focusedText()) === 'Te necesita' || null, 'foco en el título');
        assert.equal(await s.focusedText(), 'Te necesita', 'sin avisos, el foco va al título de la bandeja');
      } finally {
        await s.close().catch(() => {});
      }
    }

    // 4. Daemon anterior: no conoce las peticiones. El aviso se queda, y se dice por qué.
    {
      const s = await session(1280, 900);
      try {
        await s.open('?daemon=antiguo');
        assert.ok(await s.selectCard(KEYS.error));
        await s.until(async () => (await s.buttonsOf(KEYS.error)).some((text) => text.startsWith('Descartar')) || null, 'Descartar');
        await s.click(`li[data-attention-key="${KEYS.error}"] button[aria-label^="Descartar: "]`);
        await s.until(async () => /sigue en la bandeja/.test(await s.alertText()) || null, 'aviso de daemon anterior');
        assert.deepEqual(await s.visibleKeys(), ALL, 'sin retirada optimista: el aviso sigue');
        await s.clickHeader('Limpiar avisos');
        await s.until(async () => /siguen en la bandeja/.test(await s.alertText()) || null, 'aviso de limpieza');
        assert.deepEqual(await s.visibleKeys(), ALL, 'la limpieza fallida no quita nada');
        await s.shot('daemon-antiguo');
      } finally {
        await s.close().catch(() => {});
      }
    }
  } finally {
    driver?.kill();
    await vite.close();
  }
});

async function waitUntil(check: () => Promise<boolean>, child: ReturnType<typeof spawn>, timeout = 20_000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error('chromedriver terminó antes de estar listo');
    if (await check()) return;
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
  throw new Error('chromedriver no respondió a tiempo');
}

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
