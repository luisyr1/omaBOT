import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const root = fileURLToPath(new URL('..', import.meta.url));

// En un proceso aparte y sin cierre forzado: si algo queda abierto, no termina.
function run(config: string) {
  const script = `
    import { createServer } from './tests/vite-server.ts';
    const vite = await createServer(${config});
    console.log(JSON.stringify({ cacheDir: vite.config.cacheDir, watch: vite.config.server.watch }));
    await vite.close();`;
  return spawnSync(process.execPath, ['--input-type=module', '-e', script], { cwd: root, encoding: 'utf8', timeout: 60_000 });
}
const base = `logLevel: 'silent', server: { middlewareMode: true, hmr: false, ws: false }, optimizeDeps: { noDiscovery: true, include: [] }`;

test('cada proceso prepara las dependencias en su propia caché y la borra al salir', () => {
  const [first, second] = [run(`{ ${base} }`), run(`{ ${base} }`)].map((result) => {
    assert.equal(result.status, 0, result.stderr);
    return JSON.parse(result.stdout) as { cacheDir: string; watch: unknown };
  });
  assert.notEqual(first.cacheDir, second.cacheDir);
  for (const { cacheDir, watch } of [first, second]) {
    assert.doesNotMatch(cacheDir, /node_modules/);
    assert.equal(existsSync(cacheDir), false);
    assert.equal(watch, null);
  }
});

test('si Vite no arranca, el proceso termina y muestra el error', () => {
  const failing = `{ name: 'falla', buildStart() { throw new Error('arranque fallido a propósito'); } }`;
  const result = run(`{ ${base}, plugins: [${failing}] }`);
  assert.equal(result.signal, null, 'el proceso se quedó colgado');
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /arranque fallido a propósito/);
});
