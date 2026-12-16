// Panel de merge (#82, #537), sin interfaz. `npm run test:unit`.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { approveGate, conflictsFact } from '../src/lib/merge.ts';
import { compactChips } from '../src/lib/pr-card.ts';
import type { MergeReadiness } from '../src/lib/types.ts';

const ready = (over: Partial<MergeReadiness> = {}): MergeReadiness => ({
  task_id: 't1',
  repo: 'equipo/proyecto',
  pr_number: 42,
  pr_url: 'https://forja.example/equipo/proyecto/pulls/42',
  pr_title: 'Añade el saludo',
  head: 'bot/t1-saludo',
  base: 'main',
  head_sha: 'abc1234def',
  draft: false,
  merged: false,
  open: true,
  ci: 'success',
  conflicts: false,
  conflicts_known: true,
  changes_requested: false,
  ready: true,
  ...over,
});

test('conflictos: si la forja no lo sabe, en ámbar y sin afirmar que no los hay', () => {
  const unknown = ready({ conflicts_known: false });
  assert.deepEqual(conflictsFact(unknown), { text: 'Conflictos: sin datos', tone: 'warn' });
  // El mismo texto que la tarjeta «PR listo».
  assert.equal(conflictsFact(unknown).text, compactChips(unknown)[2].text);
  assert.deepEqual(conflictsFact(ready()), { text: 'Sin conflictos', tone: 'ok' });
});

test('conflictos: con un daemon anterior, sin el campo, se queda como estaba', () => {
  assert.deepEqual(conflictsFact(ready({ conflicts_known: undefined })), { text: 'Sin conflictos', tone: 'ok' });
});

test('conflictos: si los hay, se dice siempre', () => {
  for (const conflicts_known of [true, false, undefined]) {
    assert.deepEqual(conflictsFact(ready({ conflicts: true, conflicts_known })), { text: 'Con conflictos', tone: 'bad' });
  }
});

test('que no consten los conflictos no cambia si se puede aprobar', () => {
  for (const conflicts_known of [true, false, undefined]) {
    assert.equal(approveGate(ready({ conflicts_known }), 'abc1234def', false).enabled, true);
  }
});
