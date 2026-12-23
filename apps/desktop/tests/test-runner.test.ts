// El propio lanzador: que ninguna prueba se quede sin ejecutar y que nada colgado pase en silencio.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { globSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

const command: string = JSON.parse(readFileSync('package.json', 'utf8')).scripts['test:unit'];

function launch(source: string) {
  const dir = mkdtempSync(join(tmpdir(), 'ob-lanzador-'));
  try {
    const file = join(dir, 'a.test.mjs');
    writeFileSync(file, source);
    const { NODE_TEST_CONTEXT: _, ...env } = process.env;
    // Las mismas opciones que `npm run test:unit`.
    const options = command.split('&&')[0].split(' ').filter((word) => /^(--|\.\/)/.test(word));
    const run = spawnSync(process.execPath, [...options, '--test-reporter=tap', file], { encoding: 'utf8', env: { ...env, OMABOT_TEST_IDLE_MS: '700' }, timeout: 60_000 });
    return { ...run, count: Number(run.stdout.match(/^# tests (\d+)/m)?.[1]) };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('se ejecutan también las pruebas registradas después de un await', () => {
  const run = launch(`import test from 'node:test'; test('uno', () => {}); await new Promise((ok) => setTimeout(ok, 300)); for (const n of [2, 3]) test('n' + n, () => {});`);
  assert.equal(run.status, 0, run.stdout);
  assert.equal(run.count, 3);
});

test('un fichero que deja algo abierto falla y dice cuál es', () => {
  const run = launch(`import test from 'node:test'; test('uno', () => {}); setInterval(() => {}, 1000);`);
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stdout + run.stderr, /a\.test\.mjs: las pruebas han acabado y queda algo abierto \(.*Timeout/);
});

test('un fichero que se cuelga antes de su primera prueba también falla y dice cuál es', () => {
  for (const source of [
    `import test from 'node:test'; setInterval(() => {}, 1000); await new Promise(() => {}); test('uno', () => {});`,
    `import test, { before } from 'node:test'; before(() => new Promise(() => setInterval(() => {}, 1000))); test('uno', () => {});`,
  ]) {
    const run = launch(source);
    assert.equal(run.status, 1, run.stdout);
    assert.match(run.stdout + run.stderr, /a\.test\.mjs: no ha empezado ninguna prueba/);
  }
});

test('el límite no corta al lanzador mientras un fichero sigue con sus pruebas', () => {
  const run = launch(`import test from 'node:test'; test('larga', () => new Promise((ok) => setTimeout(ok, 1800)));`);
  assert.equal(run.status, 0, run.stdout + run.stderr);
});

test('las dos tandas usan las mismas opciones y no falta ninguna prueba de navegador', () => {
  const [unit, browser] = command.split('&&').map((part) => part.trim().split(' '));
  assert.deepEqual(unit.filter((word) => word.startsWith('-')), browser.filter((word) => word.startsWith('-')));
  assert.ok(!command.includes('--test-force-exit'));
  // Con un patrón y no con una lista: una prueba nueva entra sola, en su tanda y no en la otra.
  const patterns = [unit, browser].map((words) => words.filter((word) => word.includes('*')).map((word) => word.replaceAll('"', '')));
  assert.deepEqual(patterns, [['tests/**/*.test.ts'], ['tests/**/*.browser.ts']]);
  const found = globSync(patterns[1]!).sort();
  assert.ok(found.length > 0);
  assert.deepEqual(found, readdirSync('tests').filter((name) => name.endsWith('.browser.ts')).map((name) => `tests/${name}`).sort());
});
