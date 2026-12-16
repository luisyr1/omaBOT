// Desde la raíz, con Node >= 22.15, flock y las dependencias de Rust en caché:
// cargo build --offline --locked -p omabot-cli --bin omabot
// node scripts/test_update_cli_desktop.mjs
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { closeSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

// update.ts importa Svelte para la vista. El adaptador solo usa isOffer.
// Deja los stores inutilizables para ejecutar esta prueba sin instalar npm.
registerHooks({
  resolve(name, context, next) {
    if (name === 'svelte/store') {
      return { shortCircuit: true, url: 'data:text/javascript,export let get,writable' };
    }
    return next(name, context);
  },
});
const { cliAdapter } = await import('../apps/desktop/src/lib/updateCli.ts');
const root = fileURLToPath(new URL('../', import.meta.url));
const binary = resolve(root, process.env.CARGO_TARGET_DIR || 'target', 'debug', 'omabot');
const id = '00000000-0000-4000-8000-000000000001';
const other = '00000000-0000-4000-8000-000000000002';

test('Al reabrir, cada perfil consume solo su aviso y nunca instala', async t => {
  const home = mkdtempSync(join(tmpdir(), 'omabot-reopen-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const state = join(home, 'state');
  const pending = new Map();
  const storage = {
    getItem: key => pending.get(key) ?? null,
    setItem: (key, value) => pending.set(key, value),
    removeItem: key => pending.delete(key),
  };

  function save(profile, operation_id, status) {
    const dir = join(state, 'omabot-' + profile, 'updates');
    mkdirSync(dir, { recursive: true });
    const path = join(dir, 'result.json');
    writeFileSync(path, JSON.stringify({ operation_id, status }));
    return path;
  }

  async function reopen(profile, status, expected, { retry = false, reason } = {}) {
    const calls = [];
    let child, result;
    const output = join(home, 'stdout');
    const adapter = cliAdapter(profile, storage, async request => {
      calls.push(request);
      if (request.action !== 'result') throw new Error('Solo se permite consultar el resultado');
      // Evita los sockets que Node usa para las tuberías en entornos aislados.
      const fd = openSync(output, 'w');
      try {
        child = spawnSync(binary, [
          '--profile', profile, 'actualizar', '--resultado', request.id, '--json',
        ], {
          cwd: home, stdio: ['ignore', fd, 'ignore'], timeout: 5000,
          env: { HOME: home, XDG_STATE_HOME: state, PATH: '' },
        });
      } finally {
        closeSync(fd);
      }
      result = JSON.parse(readFileSync(output, 'utf8'));
      return result;
    });
    const key = 'omabot.update.' + profile;
    const requested = pending.get(key);
    const snapshot = await adapter.check();
    assert.deepEqual(calls, [{ action: 'result', id: requested }]);
    if (child.error) throw child.error;
    assert.equal(child.status, status === 'installed' ? 0 : 1);
    assert.equal(result.status, status);
    if (status === 'install_error') assert.equal(result.reason, reason);
    assert.equal(result.can_install, false);
    if (retry || status === 'no_result') assert.equal(Object.hasOwn(result, 'operation_id'), false);
    else assert.equal(result.operation_id, requested);
    assert.deepEqual(snapshot, expected);
    if (retry) assert.equal(pending.get(key), requested);
    else assert.equal(pending.has(key), false);
    if (profile === 'a') {
      assert.equal(pending.get('omabot.update.b'), id);
      assert.deepEqual(readFileSync(saved), original);
    }
  }

  const saved = save('b', id, 'installed');
  const original = readFileSync(saved);
  pending.set('omabot.update.b', id);
  pending.set('omabot.update.a', id);
  await reopen('a', 'no_result', { state: 'failed' });

  save('a', other, 'interrupted');
  pending.set('omabot.update.a', id);
  await reopen('a', 'no_result', { state: 'failed' });
  pending.set('omabot.update.a', other);
  await reopen('a', 'interrupted', { state: 'failed' });

  const record = save('a', other, 'installed');
  pending.set('omabot.update.a', other);
  // El descriptor compartido mantiene el bloqueo hasta que lo cierre Node.
  const lock = openSync(join(state, 'omabot-a', 'updates', 'update.lock'), 'a');
  try {
    const held = spawnSync('flock', ['-n', '3'], {
      stdio: ['ignore', 'ignore', 'inherit', lock], timeout: 5000,
    });
    if (held.error) throw held.error;
    assert.equal(held.status, 0);
    await reopen('a', 'busy', { state: 'busy' }, { retry: true });
  } finally {
    closeSync(lock);
  }
  await reopen('a', 'installed', { state: 'updated', reopen: false });

  // Solo el state_error registrado con UUID es terminal.
  pending.set('omabot.update.a', other);
  writeFileSync(record, '{');
  await reopen('a', 'state_error', { state: 'failed' }, { retry: true });
  save('a', other, 'state_error');
  await reopen('a', 'state_error', { state: 'failed' });

  // La CLI guarda el motivo como estado y lo expone como reason al consultar.
  for (const reason of [undefined, 'profile_error', 'build_error', 'unsupported_daemon']) {
    pending.set('omabot.update.a', other);
    save('a', other, reason ?? 'install_error');
    const expected = reason === undefined ? { state: 'failed' } : { state: 'failed', reason };
    await reopen('a', 'install_error', expected, { reason });
  }
  await reopen('b', 'installed', { state: 'updated', reopen: false });
});
