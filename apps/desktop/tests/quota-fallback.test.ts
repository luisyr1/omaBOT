import test from 'node:test';
import assert from 'node:assert/strict';
import { quotaMode, quotaCandidates, fallbackSettings, moveFallback } from '../src/lib/quotaFallback.ts';
import type { EngineEntry } from '../src/lib/types.ts';

test('el relevo es optativo, conserva la configuración anterior y se puede desactivar', () => {
  const prior = { engines: ['codex', 'ollama:qwen3'], wait_for_reset: false };
  assert.equal(quotaMode(prior), false);
  assert.equal(quotaMode({ ...prior, quota_only: false }), false);
  assert.equal(quotaMode({ ...prior, engines: [] }), false);
  assert.equal(quotaMode({ ...prior, quota_only: false, engines: [] }), true);
  assert.deepEqual(fallbackSettings(true, 'codex-app', 'ollama', true), {
    engines: ['codex-app'], wait_for_reset: false, quota_only: true,
  });
  assert.deepEqual(fallbackSettings(true, '', 'ollama', true).engines, []);
  assert.deepEqual(fallbackSettings(false, 'claude', 'codex, ollama:qwen3', false).engines, prior.engines);
});

test('cambia el orden sin perder el modelo ni alterar la lista original', () => {
  const original = ['codex', 'ollama:qwen3:8b', 'claude'];
  assert.deepEqual(moveFallback(original, 1, -1), ['ollama:qwen3:8b', 'codex', 'claude']);
  assert.deepEqual(moveFallback(original, 1, 1), ['codex', 'claude', 'ollama:qwen3:8b']);
  assert.deepEqual(moveFallback(original, 0, -1), original);
  assert.deepEqual(original, ['codex', 'ollama:qwen3:8b', 'claude']);
});

test('excluye el motor principal y las dos variantes de la misma cuenta Codex', () => {
  const entries = ['codex', 'codex-app', 'claude', 'ollama'].map(id =>
    ({ id, kind: id === 'ollama' ? 'api' : 'cli' } as EngineEntry));
  assert.deepEqual(quotaCandidates(entries, 'codex').map(e => e.id), ['claude', 'ollama']);
  assert.deepEqual(quotaCandidates(entries, 'claude').map(e => e.id), ['codex-app', 'ollama']);
});
