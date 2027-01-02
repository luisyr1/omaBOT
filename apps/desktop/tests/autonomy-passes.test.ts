import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reconcileLatePasses } from '../src/lib/autonomy-passes.ts';

test('retira pases de encendido invalidados y conserva el que aún puede estar pendiente', () => {
  const late = new Set<string | undefined>(['antiguo-1', 'antiguo-2', 'vigente-3']);

  reconcileLatePasses(late, { state: 'off', pass: 'vigente-3' });

  assert.deepEqual([...late], ['vigente-3']);
});

test('sin un pase actual no afirma que ningún encendido pendiente sea inválido', () => {
  const late = new Set<string | undefined>(['pase-1', undefined]);

  reconcileLatePasses(late, { state: 'off' });

  assert.deepEqual([...late], ['pase-1', undefined]);
});

test('un pase de apagado nuevo vacía acumulación de respuestas perdidas anteriores', () => {
  const late = new Set<string | undefined>(Array.from({ length: 1_000 }, (_, i) => `pase-${i}`));

  reconcileLatePasses(late, { state: 'off', pass: 'pase-1000' });

  assert.equal(late.size, 0);
});

test('un encendido visible no prueba que los pases pendientes se hayan consumido', () => {
  const late = new Set<string | undefined>(['pase-1', undefined, 'pase-2']);

  reconcileLatePasses(late, { state: 'on' });

  assert.deepEqual([...late], ['pase-1', undefined, 'pase-2']);
});

test('una respuesta sin estado definitivo conserva los pases pendientes', () => {
  const late = new Set<string | undefined>(['pase-1']);

  reconcileLatePasses(late, { state: 'unknown' });

  assert.deepEqual([...late], ['pase-1']);
});
