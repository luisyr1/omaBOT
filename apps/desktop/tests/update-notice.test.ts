import assert from 'node:assert/strict';
import { execFile, spawnSync } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { promisify } from 'node:util';
import { get } from 'svelte/store';
import { createUpdateNotice, readOnlyNotice, type UpdateOffer, type UpdateProgress, type UpdateResult } from '../src/lib/update.ts';

const available = {
  status: 'available', can_install: false,
  origin: { channel: 'development', url: 'https://example.invalid/omabot.git', branch: 'main' },
  installed: { version: '0.4.0', sha: 'a'.repeat(40) },
  candidate: { version: '0.4.0', sha: 'b'.repeat(40) },
} as const;

test('Solo available avisa y can_install=false impide instalar', async () => {
  let calls = 0;
  for (const result of [
    { ...available, status: 'up_to_date', installed: available.candidate },
    { ...available, status: 'unknown_revision', installed: { version: '0.4.0', sha: null } },
    available,
  ] as const) {
    const notice = createUpdateNotice({
      async check() { return { state: 'checked', result }; },
      async install() { calls++; return { state: 'failed' }; },
    });
    await notice.check();
    assert.equal(get(notice)?.state, result.status === 'available' ? 'checked' : undefined);
    await notice.install();
  }
  assert.equal(calls, 0);
});

test('El reinicio conserva la operación y el progreso tardío no sustituye el resultado', async () => {
  const offer = { ...available, can_install: true };
  const pending = Promise.withResolvers<UpdateResult>();
  let progress: (step: UpdateProgress) => void;
  let calls = 0;
  const notice = createUpdateNotice({
    async check() { return { state: 'checked', result: offer }; },
    install(selected, report) {
      calls++;
      assert.deepEqual(selected, offer);
      progress = report;
      return pending.promise;
    },
  });
  await notice.check();
  const operation = notice.install();
  for (const step of ['waiting', 'installing'] as const) {
    progress!(step);
    assert.deepEqual(get(notice), { state: 'progress', step });
  }
  progress!('restarting');
  await notice.check();
  assert.deepEqual(get(notice), { state: 'progress', step: 'restarting' });
  void notice.install();
  assert.equal(calls, 1);
  const result = { state: 'updated', reopen: true } as const;
  pending.resolve(result);
  await operation;
  progress!('waiting');
  assert.deepEqual(get(notice), result);
  const reopened = createUpdateNotice({ async check() { return result; } });
  await reopened.check();
  assert.deepEqual(get(reopened), result);
  await notice.check();
  assert.equal(get(notice)?.state, 'checked');
});

test('La consulta de solo lectura comparte la petición', async () => {
  const pending = Promise.withResolvers<unknown>();
  let calls = 0;
  const notice = readOnlyNotice(() => { calls++; return pending.promise; });
  const first = notice.check();
  await notice.check();
  assert.equal(calls, 1);
  const result = { ...available, schema: 1, type: 'result', message: 'Hay una actualización' };
  pending.resolve(result);
  await first;
  assert.deepEqual(get(notice), { state: 'checked', offer: result });
});

test('El aviso de solo lectura conserva la oferta de la CLI sin permitir instalar', async () => {
  const fixture = new URL('../../../crates/omabot-cli/tests/fixtures/update-available.json', import.meta.url);
  const result = JSON.parse(await readFile(fixture, 'utf8'));
  let response = result;
  const notice = readOnlyNotice(async () => response);
  const states: unknown[] = [];
  const unsubscribe = notice.subscribe(state => states.push(state));
  await notice.check();
  const shown = { state: 'checked', offer: { ...result, can_install: false } };
  assert.deepEqual(get(notice), shown);
  assert.equal(result.can_install, true);
  await notice.install();
  unsubscribe();
  assert.deepEqual(states, [undefined, shown]);
  for (const [status, sha] of [['up_to_date', result.candidate.sha], ['unknown_revision', null]]) {
    response = { ...result, status, can_install: false, installed: { ...result.installed, sha } };
    await notice.check();
    assert.equal(get(notice), undefined);
  }
});

test('Cada intento requiere confirmar el origen y SHA visibles, incluso tras reabrir', async () => {
  const offer = structuredClone<UpdateOffer>({ ...available, can_install: true });
  const requests: UpdateOffer[] = [];
  let saved: UpdateResult | undefined;
  const open = () => createUpdateNotice({
    async check() {
      if (saved) return saved;
      return { state: 'checked', result: offer };
    },
    async install(selected) {
      requests.push(selected);
      saved = { state: 'failed' };
      return saved;
    },
  });
  let notice = open();
  await notice.check();
  const shown = structuredClone(offer);
  offer.origin.branch = 'next';
  offer.candidate.sha = 'c'.repeat(40);
  await Promise.all([notice.install(), notice.install()]);
  assert.deepEqual(requests, [shown]);
  notice = open();
  await notice.check();
  assert.deepEqual(get(notice), { state: 'failed' });
  saved = undefined;
  await notice.check();
  assert.deepEqual(get(notice), { state: 'checked', offer });
  assert.equal(requests.length, 1);
  await notice.install();
  assert.deepEqual(requests, [shown, offer]);
});

test('Una consulta pendiente retira la oferta anterior y conserva el fallo al reintentar', async () => {
  const pending = Promise.withResolvers<UpdateResult>();
  const offer = { ...available, can_install: true };
  let first = true;
  const notice = createUpdateNotice({
    async check() {
      if (!first) return pending.promise;
      first = false;
      return { state: 'checked', result: offer };
    },
  });
  await notice.check();
  assert.equal(get(notice)?.state, 'checked');
  const refresh = notice.check();
  assert.equal(get(notice), undefined);
  pending.resolve({ state: 'failed' });
  await refresh;
  const retry = notice.check();
  assert.deepEqual(get(notice), { state: 'failed' });
  await retry;
});

test('Aviso de actualización a 480 y 1280 px', async (t) => {
  if (spawnSync('chromium', ['--version']).status !== 0) return t.skip('Falta Chromium');
  const { createServer } = await import('./vite-server.ts');
  const dir = await mkdtemp(join(tmpdir(), 'omabot-update-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const vite = await createServer({
    cacheDir: join(dir, 'vite'),
    server: { host: '127.0.0.1', port: 0, strictPort: false, hmr: false },
    optimizeDeps: { noDiscovery: true, include: [] },
    plugins: [{
      name: 'update-notice-test',
      configureServer(server) {
        server.middlewares.use('/notice', (_, res) => {
          res.setHeader('Content-Type', 'text/html; charset=utf-8');
          res.end(`<!doctype html><body><script type="module">
            import { checkUpdateNotice } from '/e2e/update-notice.ts';
            try {
              const { width } = await checkUpdateNotice(document.body);
              parent.document.body.append('OK-' + width);
            } catch (error) { parent.document.body.append(error.message); }
          </script>`);
        });
        server.middlewares.use('/sizes', (_, res) => {
          res.setHeader('Content-Type', 'text/html');
          res.end('<!doctype html><iframe width="480" height="800" src="/notice"></iframe>' +
            '<iframe width="1280" height="800" src="/notice"></iframe>');
        });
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
  const { stdout } = await promisify(execFile)('chromium', [
    '--headless', '--no-sandbox', '--disable-dev-shm-usage', '--disable-background-networking',
    '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', '--virtual-time-budget=5000',
    new URL('/sizes', vite.resolvedUrls!.local[0]).href,
  ], { timeout: 30000 });
  for (const width of [480, 1280]) {
    await t.test(`Chromium a ${width} px`, () => assert.ok(stdout.includes('OK-' + width), stdout));
  }
});
