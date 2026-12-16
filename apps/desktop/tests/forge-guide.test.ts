import assert from 'node:assert/strict';
import test from 'node:test';
import { forgeBase, reconcileForgeGuide, saveThroughForgeGuide, type ForgeGuideState } from '../src/lib/forge-guide.ts';
import type { Plugin } from '../src/lib/types.ts';

test('el alta guardada con respuesta perdida bloquea otros borradores hasta verla en la lista', async () => {
  const state: ForgeGuideState = {};
  const first = { kind: 'gitea', base: 'https://forja.example.invalid', name: 'Forja de prueba' } as const;
  const other = { kind: 'github', base: '', name: 'Otra' } as const;
  const stored = { id: 'existente', kind: first.kind, display_name: first.name,
    config: { base_url: first.base }, secrets: ['token'], enabled: true, created_at_ms: 0 } satisfies Plugin;

  const persisted = [stored];
  let sends = 0;
  const savePlugin = async () => {
    sends++;
    persisted.push({ ...stored, id: 'aceptado-sin-respuesta' });
    throw new Error('respuesta perdida');
  };
  const saving = saveThroughForgeGuide(state, first, [stored], savePlugin);
  assert.equal((await saveThroughForgeGuide(state, other, [stored], savePlugin)).status, 'blocked');
  assert.equal((await saving).status, 'uncertain');
  assert.equal((await saveThroughForgeGuide(state, other, [stored], savePlugin)).status, 'blocked');
  assert.equal(reconcileForgeGuide(state, [stored]), false);
  // Descartar los borradores y reabrir el formulario solo crea una nueva vista.
  const reopened = state;
  assert.equal(reopened.attempt?.phase, 'uncertain');
  assert.equal((await saveThroughForgeGuide(reopened, first, [stored], savePlugin)).status, 'blocked');
  assert.equal(sends, 1);
  assert.equal(reconcileForgeGuide(reopened, persisted), true);
  assert.equal(reopened.attempt, undefined);
});

test('un rechazo confirmado permite corregir y volver a enviar el alta', async () => {
  const state: ForgeGuideState = {};
  const destination = { kind: 'github', base: '', name: 'Forja de prueba' } as const;
  const plugin = { id: 'guardado', kind: destination.kind, display_name: destination.name,
    config: {}, secrets: [], enabled: true, created_at_ms: 0 } satisfies Plugin;
  assert.equal((await saveThroughForgeGuide(state, destination, [], async () => null)).status, 'rejected');
  assert.equal(state.attempt, undefined);
  assert.deepEqual(await saveThroughForgeGuide(state, destination, [], async () => plugin), {
    status: 'saved', plugin,
  });
});

test('la guía rechaza URL locales al formulario sin guardar ni retener una clave', () => {
  assert.equal(forgeBase('github', 'ftp://invalid.example'), undefined);
  assert.equal(forgeBase('github', 'https://usuario@invalid.example'), undefined);
  assert.equal(forgeBase('github', ''), '');
  assert.equal(forgeBase('gitea', ''), undefined);
  assert.equal(forgeBase('gitea', ' https://forja.example.invalid/git/ '), 'https://forja.example.invalid/git');
});
