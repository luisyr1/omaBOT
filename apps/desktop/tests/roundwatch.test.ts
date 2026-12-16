// RONDA.md desde el editor del agente (#412), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { isWatchConflict, watchStatus } from '../src/lib/roundwatch.ts';

test('cambios sin guardar y cambios de fuera', () => {
  const loaded = { watch: 'Vigila la CI', watch_version: 'a1' };
  assert.deepEqual(watchStatus('Vigila la CI', loaded, loaded), { dirty: false, outdated: false });
  assert.deepEqual(watchStatus('Vigila la CI y los PR', loaded, loaded), { dirty: true, outdated: false });
  // Otro lo cambió (round_changed con otra versión): guardar daría conflicto.
  const live = { watch: 'Otra cosa', watch_version: 'b2' };
  assert.deepEqual(watchStatus('Vigila la CI y los PR', loaded, live), { dirty: true, outdated: true });
  // Sin evento todavía, o de un omabotd sin versiones: se compara el texto.
  assert.deepEqual(watchStatus('x', loaded, null), { dirty: true, outdated: false });
  assert.deepEqual(watchStatus('', { watch: '' }, { watch: 'nuevo' }), { dirty: false, outdated: true });
});

test('reconoce el conflicto del daemon', () => {
  assert.ok(isWatchConflict('RONDA.md ha cambiado desde que lo abriste: vuelve a cargarlo o guarda igualmente para sustituirlo'));
  assert.ok(!isWatchConflict('no existe el bot'));
});
