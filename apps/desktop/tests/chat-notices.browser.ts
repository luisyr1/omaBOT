import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { promisify } from 'node:util';
import { createServer } from './vite-server.ts';

test('Chat conserva avisos por canal al cambiar y desmontarse', { timeout: 60_000 }, async t => {
  const vite = await createServer({
    server: { host: '127.0.0.1', port: 0, strictPort: false },
    optimizeDeps: { noDiscovery: true, include: [] },
  });
  const profile = await mkdtemp(join(tmpdir(), 'chat-notices-'));
  t.after(async () => {
    await vite.close();
    await rm(profile, { recursive: true, force: true });
  });
  try {
    await vite.listen();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'EPERM') return t.skip('El entorno bloquea el puerto local que necesita la prueba');
    throw error;
  }
  const address = vite.httpServer?.address();
  assert.ok(address && typeof address !== 'string');
  const url = `http://127.0.0.1:${address.port}/tests/fixtures/chat-notices.html`;
  try {
    const { stdout } = await promisify(execFile)('chromium', [
      '--headless', '--no-sandbox', '--disable-dev-shm-usage', '--disable-background-networking',
      `--user-data-dir=${join(profile, 'profile')}`, '--dump-dom', '--virtual-time-budget=5000', url,
    ], { encoding: 'utf8', timeout: 45_000, maxBuffer: 8 * 1024 * 1024 });
    assert.match(stdout, /<html[^>]*data-result="ok"/);
  } catch (error) {
    const run = error as NodeJS.ErrnoException & { stderr?: string };
    if (run.code === 'ENOENT') return t.skip('Chromium no está instalado');
    if (run.stderr?.includes('setsockopt: Operation not permitted')) {
      return t.skip('El entorno bloquea el arranque de Chromium');
    }
    throw error;
  }
});
