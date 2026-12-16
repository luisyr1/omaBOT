import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer as createNetServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { createServer } from './vite-server.ts';

async function waitFor(probe: () => Promise<boolean>, description: string) {
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    if (await probe()) return;
    await delay(50);
  }
  assert.fail(description);
}

test('IA de Redactor en la guía del equipo con el puente simulado', { timeout: 120_000 }, async (t) => {
  for (const program of ['chromium', 'chromedriver']) {
    if (spawnSync(program, ['--version'], { stdio: 'ignore' }).status !== 0) {
      return t.skip(`Falta ${program}`);
    }
  }
  const cacheDir = await mkdtemp(join(tmpdir(), 'omabot-team-engine-'));
  t.after(() => rm(cacheDir, { recursive: true, force: true }));
  const vite = await createServer({
    cacheDir, server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
    // Conserva el puente de la galería y monta solo la guía. Evita compilar el resto
    // del escritorio a la vez que las pruebas de navegación por Ajustes.
    plugins: [{
      name: 'team-only',
      enforce: 'pre',
      load(id) {
        if (id.endsWith('/src/lib/AgentEditor.svelte')) return '<p>Editor fuera de la prueba</p>';
        if (id.endsWith('/src/App.svelte')) return `
          <script>
            import TeamSetup from './lib/TeamSetup.svelte';
            import { store } from './lib/store.svelte';
            const started = store.start();
          </script>
          {#await started then}
            <TeamSetup onExit={() => {}} />
          {/await}
        `;
      },
    }],
  });
  t.after(() => vite.close());
  try {
    await vite.listen();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'EPERM') return t.skip('Puerto local bloqueado');
    throw error;
  }
  const appPort = (vite.httpServer?.address() as { port: number }).port;
  const socket = createNetServer();
  await new Promise<void>((resolve, reject) => {
    socket.once('error', reject);
    socket.listen(0, '127.0.0.1', resolve);
  });
  const { port } = socket.address() as { port: number };
  await new Promise<void>((resolve) => socket.close(() => resolve()));
  const driver = spawn('chromedriver', [`--port=${port}`, '--allowed-ips=127.0.0.1'], { stdio: 'ignore' });
  const wd = async (method: string, route: string, body?: unknown) => {
    const response = await fetch(`http://127.0.0.1:${port}${route}`, {
      method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
    });
    const { value } = await response.json();
    if (!response.ok) throw new Error(value.message);
    return value;
  };
  let session = '';
  try {
    await waitFor(async () => (await wd('GET', '/status').catch(() => null))?.ready, 'ChromeDriver no arrancó');
    const { sessionId } = await wd('POST', '/session', {
      capabilities: { alwaysMatch: { browserName: 'chrome', 'goog:chromeOptions': {
        args: ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage'],
      } } },
    });
    session = `/session/${sessionId}`;
    const run = (script: string) => wd('POST', session + '/execute/sync', {
      script: `
        const gallery = window.__gallery;
        const card = document.querySelector('[data-proposal="writer"]')?.closest('.card');
        const add = card?.querySelector('button.primary');
        ${script}`, args: [],
    });
    for (const duringCheck of [false, true]) {
      await t.test(duringCheck ? 'la consulta previa cambia la IA y exige otro clic' : 'el evento actualiza la propuesta abierta', async () => {
        await wd('POST', session + '/url', { url: `http://127.0.0.1:${appPort}/e2e/team-gallery.html?screen=team&state=solo` });
        await waitFor(() => run('return add?.matches(":enabled") && card.innerText.includes("IA sugerida: Claude Code")'),
          'No apareció la propuesta inicial de Redactor');
        if (duringCheck) {
          // Sin evento, la guía solo descubre el cambio al consultar list_bots antes del alta.
          await run('gallery.updateFromServer("bot-coordi", { engine: "codex" }); add.click()');
          await waitFor(() => run('return add?.matches(":enabled") && document.querySelector("main [role=status]")?.innerText.includes("Revisa la IA sugerida")'),
            'Falta el aviso de revisión');
          assert.deepEqual(await run('return gallery.created'), []);
        } else {
          await run('return gallery.updateFromServerAndEmit("bot-coordi", { engine: "codex" })');
        }
        await waitFor(() => run('return card?.innerText.includes("IA sugerida: Codex")'), 'La propuesta conserva la IA anterior');
        await run('add.click()');
        await waitFor(() => run('return !!gallery.storeBot("bot-writer")'), 'No se creó Redactor');
        assert.deepEqual(await run('return gallery.created'), ['bot-writer']);
        assert.equal(await run('return gallery.storeBot("bot-writer").engine'), 'codex');
      });
    }
  } finally {
    if (session) await wd('DELETE', session).catch(() => {});
    driver.kill();
  }
});
